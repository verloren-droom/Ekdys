//! Authenticate an owned archive before decoding its fixed entries.

use crate::{
    HashedPayload, MAX_SOURCE_BYTES, PLUGIN_MANIFEST_FILE, Package, Payload, payload::CHUNK,
};
use ekdys_core::{MAX_MANIFEST_BYTES, encoding::parse_hex};
use flate2::bufread::GzDecoder;
#[cfg(test)]
use ring::digest::SHA256;
use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
};

// Tar writers may pad to a record boundary after the two end blocks.
const MAX_PADDING: u64 = 256 * 1024;
const MAX_EXPANSION: u64 = 128;
const INVALID: &str = "package_archive_invalid";
const TOO_LARGE: &str = "package_archive_too_large";

impl Package {
    pub fn load_archive(
        path: &Path,
        expected: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        Self::read_archive(path, Some(expected), check).map(|(package, _)| package)
    }

    /// Validate a local archive and return the package and compressed file digest.
    pub fn read_archive(
        path: &Path,
        expected: Option<&str>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(Self, [u8; 32]), &'static str> {
        let expected = archive_digest(expected)?;
        check()?;
        let (mut file, metadata) =
            ekdys_private::files::open_public(path).map_err(|_| "package_archive_rejected")?;
        let size = usize::try_from(metadata.len()).map_err(|_| INVALID)?;
        let bytes = HashedPayload::receive(size, |chunk| {
            check()?;
            file.read_exact(chunk).map_err(|_| "package_unreadable")
        })?;
        if file.read(&mut [0]).map_err(|_| INVALID)? != 0 {
            return Err(INVALID);
        }
        Self::decode_archive(bytes, expected, check)
    }

    pub fn load_archive_payload(
        bytes: HashedPayload,
        expected: Option<&str>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(Self, [u8; 32]), &'static str> {
        Self::decode_archive(bytes, archive_digest(expected)?, check)
    }

    fn decode_archive(
        bytes: HashedPayload,
        expected: Option<[u8; 32]>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(Self, [u8; 32]), &'static str> {
        let HashedPayload {
            bytes,
            sha256: actual,
        } = bytes;
        if expected.is_some_and(|expected| expected != actual) {
            return Err("package_archive_reference_mismatch");
        }
        check()?;
        let package = archive_files(&bytes, check)?;
        check()?;
        Ok((package, actual))
    }
}

fn archive_digest(expected: Option<&str>) -> Result<Option<[u8; 32]>, &'static str> {
    expected
        .map(|value| parse_hex(value).ok_or("package_archive_reference_invalid"))
        .transpose()
}

fn file_header(
    entry: &tar::Entry<'_, impl Read>,
    end: &mut u64,
    max: u64,
) -> Result<(String, usize), &'static str> {
    if !entry.header().entry_type().is_file() || entry.raw_header_position() != *end {
        return Err(INVALID);
    }
    let name = entry.header().path_bytes();
    let header = entry.header().as_bytes();
    let size = entry.size();
    if size == 0
        || name.len() > 100
        || header[name.len()..100].iter().any(|b| *b != 0)
        || header[157..257].iter().any(|b| *b != 0)
    {
        return Err(INVALID);
    }
    *end = size
        .div_ceil(512)
        .checked_mul(512)
        .and_then(|size| entry.raw_file_position().checked_add(size))
        .filter(|end| *end <= max.saturating_sub(1024))
        .ok_or(TOO_LARGE)?;
    let name = std::str::from_utf8(&name).map_err(|_| INVALID)?.to_owned();
    Ok((name, usize::try_from(size).map_err(|_| INVALID)?))
}

fn archive_files(
    bytes: &Payload,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<Package, &'static str> {
    let max = (bytes.len() as u64)
        .saturating_mul(MAX_EXPANSION)
        .min(u64::MAX - 1);
    let input = BufReader::with_capacity(CHUNK, bytes.reader());
    let mut archive = tar::Archive::new(GzDecoder::new(input).take(max + 1));
    let mut end = 0;
    // Read raw headers so PAX overrides, links, long names and sparse metadata
    // never affect the parser. The manifest determines all subsequent names.
    let mut entries = archive.entries().map_err(|_| INVALID)?.raw(true);
    let mut next = || {
        check()?;
        let entry = entries.next().ok_or(INVALID)?.map_err(|_| INVALID)?;
        let (name, size) = file_header(&entry, &mut end, max)?;
        Ok::<_, &'static str>((entry, name, size))
    };
    let mut manifest = None;
    let mut source = None;
    let mut script_entry = None;
    for _ in 0..2 {
        let (mut entry, name, size) = next()?;
        let (slot, limit) = if name == PLUGIN_MANIFEST_FILE {
            (&mut manifest, MAX_MANIFEST_BYTES)
        } else {
            script_entry = Some(ekdys_core::PluginEntry::from_filename(&name).ok_or(INVALID)?);
            (&mut source, MAX_SOURCE_BYTES)
        };
        if slot.is_some() {
            return Err(INVALID);
        }
        if size > limit {
            return Err(TOO_LARGE);
        }
        let mut data = vec![0; size];
        for chunk in data.chunks_mut(CHUNK) {
            check()?;
            entry.read_exact(chunk).map_err(|_| INVALID)?;
        }
        *slot = Some(String::from_utf8(data).map_err(|_| "package_encoding")?);
    }
    let package = Package::read_with_resources(
        manifest.ok_or(INVALID)?,
        |manifest| {
            if Some(manifest.main) != script_entry {
                return Err(INVALID);
            }
            source.ok_or(INVALID)
        },
        |resources| {
            for part in resources.layout().packs() {
                let (mut entry, name, size) = next()?;
                if name != part.name || size != part.bytes {
                    return Err(INVALID);
                }
                resources.receive(&name, size, |chunk| {
                    entry.read_exact(chunk).map_err(|_| INVALID)
                })?;
            }
            Ok(())
        },
        check,
    )?;
    if entries.next().is_some() {
        return Err(INVALID);
    }
    // tar stops at its first zero block (or EOF). Count that block and check
    // the rest of the padding while driving gzip through its CRC and trailer.
    let mut reader = archive.into_inner();
    let mut chunk = [0; 4096];
    loop {
        check()?;
        let count = reader.read(&mut chunk).map_err(|_| INVALID)?;
        if reader.limit() == 0 || (max + 1 - reader.limit()).saturating_sub(end) > MAX_PADDING {
            return Err(TOO_LARGE);
        }
        if chunk[..count].iter().any(|byte| *byte != 0) {
            return Err(INVALID);
        }
        if count == 0 {
            break;
        }
    }
    let expanded = max + 1 - reader.limit();
    if !expanded.is_multiple_of(512)
        || expanded < end + 1024
        || !reader
            .into_inner()
            .into_inner()
            .fill_buf()
            .map_err(|_| INVALID)?
            .is_empty()
    {
        return Err(INVALID);
    }
    Ok(package)
}

#[cfg(test)]
mod tests;
