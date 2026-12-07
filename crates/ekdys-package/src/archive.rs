//! Decode bounded public archives in memory and check any supplied artifact digest.

use crate::{MAX_SOURCE_BYTES, PLUGIN_MANIFEST_FILE, Package};
use ekdys_core::{
    MAX_MANIFEST_BYTES, MAX_PLUGIN_RESOURCES_BYTES, PLUGIN_RESOURCES_FILE, encoding::parse_hex,
};
use flate2::bufread::GzDecoder;
use ring::digest::{SHA256, digest};
use std::{fs::File, io::Read, path::Path};

pub const MAX_ARCHIVE_BYTES: usize = MAX_PLUGIN_RESOURCES_BYTES + MAX_SOURCE_BYTES + 1024 * 1024;
const MAX_TAR_BYTES: usize = MAX_PLUGIN_RESOURCES_BYTES + MAX_SOURCE_BYTES + 256 * 1024;
const CHUNK_BYTES: usize = 4096;
const MAX_EXPANSION: usize = 128;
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
        let bytes = read_file(path, check)?;
        Self::decode_archive(bytes, expected, check)
    }

    pub fn load_archive_bytes(
        bytes: Vec<u8>,
        expected: Option<&str>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(Self, [u8; 32]), &'static str> {
        Self::decode_archive(bytes, archive_digest(expected)?, check)
    }

    fn decode_archive(
        bytes: Vec<u8>,
        expected: Option<[u8; 32]>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(Self, [u8; 32]), &'static str> {
        check()?;
        if bytes.len() > MAX_ARCHIVE_BYTES {
            return Err(TOO_LARGE);
        }
        let actual = digest(&SHA256, &bytes);
        let actual = actual.as_ref().try_into().expect("SHA-256");
        if expected.is_some_and(|expected| expected != actual) {
            return Err("package_archive_reference_mismatch");
        }
        check()?;
        let (manifest, entry, source, resources) = archive_files(&bytes, check)?;
        drop(bytes);
        check()?;
        let package = Self::from_parts_with_resources(&manifest, source, resources)?;
        if package.manifest().entry != entry {
            return Err(INVALID);
        }
        check()?;
        Ok((package, actual))
    }
}

fn archive_digest(expected: Option<&str>) -> Result<Option<[u8; 32]>, &'static str> {
    expected
        .map(|value| parse_hex(value).ok_or("package_archive_reference_invalid"))
        .transpose()
}

fn read_file(
    path: &Path,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<Vec<u8>, &'static str> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK | nix::libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(crate::files::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let before = std::fs::symlink_metadata(path).map_err(|_| "package_archive_rejected")?;
    if !before.is_file() {
        return Err("package_archive_rejected");
    }
    let mut file = options.open(path).map_err(|_| "package_archive_rejected")?;
    let metadata = file.metadata().map_err(|_| "package_archive_rejected")?;
    #[cfg(windows)]
    if crate::files::is_reparse_point(&metadata) {
        return Err("package_archive_rejected");
    }
    if !metadata.is_file() {
        return Err("package_archive_rejected");
    }
    if metadata.len() > MAX_ARCHIVE_BYTES as u64 {
        return Err(TOO_LARGE);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let mut chunk = [0; CHUNK_BYTES];
    loop {
        check()?;
        let limit = chunk.len().min(MAX_ARCHIVE_BYTES + 1 - bytes.len());
        let count = match file.read(&mut chunk[..limit]) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result.map_err(|_| INVALID)?,
        };
        if count == 0 {
            return Ok(bytes);
        }
        if count > MAX_ARCHIVE_BYTES - bytes.len() {
            return Err(TOO_LARGE);
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
}

type ArchiveFiles = (String, ekdys_core::PluginEntry, String, Vec<u8>);

fn archive_files(
    bytes: &[u8],
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<ArchiveFiles, &'static str> {
    let max = MAX_TAR_BYTES.min(bytes.len() * MAX_EXPANSION) as u64;
    // One extra byte distinguishes exact-budget EOF from excess output.
    let mut archive = tar::Archive::new(GzDecoder::new(bytes).take(max + 1));
    let mut manifest = None;
    let mut source = None;
    let mut script_entry = None;
    let mut resources = None;
    let mut end = 0;
    // Raw entries expose extension headers for rejection before the library
    // could interpret long names, PAX overrides or GNU sparse metadata.
    for entry in archive.entries().map_err(|_| INVALID)?.raw(true) {
        check()?;
        let mut entry = entry.map_err(|_| INVALID)?;
        if !entry.header().entry_type().is_file() || entry.raw_header_position() != end {
            return Err(INVALID);
        }
        let name = entry.header().path_bytes();
        let (slot, entry_limit) = match name.as_ref() {
            name if name == PLUGIN_MANIFEST_FILE.as_bytes() => (&mut manifest, MAX_MANIFEST_BYTES),
            name if name == PLUGIN_RESOURCES_FILE.as_bytes() => {
                (&mut resources, MAX_PLUGIN_RESOURCES_BYTES)
            }
            name => {
                let entry = std::str::from_utf8(name)
                    .ok()
                    .and_then(ekdys_core::PluginEntry::from_filename)
                    .ok_or(INVALID)?;
                script_entry = Some(entry);
                (&mut source, MAX_SOURCE_BYTES)
            }
        };
        let header = entry.header().as_bytes();
        if slot.is_some()
            || header[name.len()..100].iter().any(|b| *b != 0)
            || header[157..257].iter().any(|b| *b != 0)
        {
            return Err(INVALID);
        }
        let size = entry.size();
        if size == 0 {
            return Err(INVALID);
        }
        if size > entry_limit as u64 {
            return Err(TOO_LARGE);
        }
        end = entry.raw_file_position() + size.div_ceil(512) * 512;
        if end + 1024 > max {
            return Err(TOO_LARGE);
        }
        let mut data = vec![0; size as usize];
        for chunk in data.chunks_mut(CHUNK_BYTES) {
            check()?;
            entry.read_exact(chunk).map_err(|_| INVALID)?;
        }
        *slot = Some(data);
    }
    // tar stops at its first zero block (or EOF). Count that block and check
    // the rest of the padding while driving gzip through its CRC and trailer.
    let mut reader = archive.into_inner();
    let mut chunk = [0; CHUNK_BYTES];
    loop {
        check()?;
        let count = reader.read(&mut chunk).map_err(|_| INVALID)?;
        if reader.limit() == 0 {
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
        || !reader.into_inner().into_inner().is_empty()
    {
        return Err(INVALID);
    }
    let text = |bytes: Option<Vec<u8>>| {
        String::from_utf8(bytes.ok_or(INVALID)?).map_err(|_| "package_encoding")
    };
    Ok((
        text(manifest)?,
        script_entry.ok_or(INVALID)?,
        text(source)?,
        resources.unwrap_or_default(),
    ))
}

#[cfg(test)]
mod tests;
