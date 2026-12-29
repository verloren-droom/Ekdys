//! A single owner for incoming public bytes. Small inputs stay in one buffer.
//! Larger ones spill to a private, automatically removed file, never a plugin path.

use ekdys_core::encoding::encode_hex;
use ring::digest::{Context, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
#[cfg(not(unix))]
use std::sync::Mutex;
use std::{
    fs::File,
    io::{self, Read, Write},
};

/// Largest length the host, worker and SDK can all represent exactly.
pub const MAX_EXACT_BYTES: usize = ekdys_core::MAX_SAFE_INTEGER as usize;

/// The digest covers exactly the incoming bytes, before any decoding.
pub struct HashedPayload {
    pub(crate) bytes: Payload,
    pub(crate) sha256: [u8; 32],
}

impl HashedPayload {
    pub fn receive(
        length: usize,
        mut fill: impl FnMut(&mut [u8]) -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        if length == 0 {
            return Err("package_archive_invalid");
        }
        let mut digest = Context::new(&SHA256);
        let bytes = Payload::receive(length, |chunk| {
            fill(chunk)?;
            digest.update(chunk);
            Ok(())
        })?;
        Ok(Self {
            bytes,
            sha256: digest.finish().as_ref().try_into().expect("SHA-256"),
        })
    }

    pub fn verified(self, expected: &str) -> Result<Payload, &'static str> {
        let expected = ekdys_core::encoding::parse_hex::<32>(expected)
            .ok_or("package_archive_reference_invalid")?;
        if self.sha256 != expected {
            return Err("package_archive_reference_mismatch");
        }
        Ok(self.bytes)
    }
}

pub(crate) const CHUNK: usize = ekdys_core::RESOURCE_BLOCK_BYTES;
const STORAGE: &str = "package_storage_unavailable";

#[derive(Default)]
pub struct Payload {
    memory: Vec<u8>,
    #[cfg(unix)]
    file: Option<File>,
    #[cfg(not(unix))]
    file: Option<Mutex<File>>,
    length: usize,
}

/// One staging file per stream, independent of the number of incoming packs.
/// Small writes (notably index entries) share a bounded output buffer.
pub(crate) struct Writer {
    file: Option<io::BufWriter<File>>,
    memory: Vec<u8>,
    expected: usize,
    written: usize,
}

impl Writer {
    pub fn new(length: usize, extra_disk_bytes: usize) -> Result<Self, &'static str> {
        if length > MAX_EXACT_BYTES {
            return Err("package_length_invalid");
        }
        let file = if length > CHUNK {
            let file = temporary_file().map_err(storage_error)?;
            check_space(
                &file,
                length
                    .checked_add(extra_disk_bytes)
                    .ok_or("package_disk_full")?,
            )?;
            Some(io::BufWriter::new(file))
        } else {
            None
        };
        Ok(Self {
            file,
            memory: Vec::with_capacity(if length <= CHUNK { length } else { 0 }),
            expected: length,
            written: 0,
        })
    }

    pub fn remaining(&self) -> usize {
        self.expected - self.written
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.len() > self.remaining() {
            return Err("package_length_invalid");
        }
        match &mut self.file {
            Some(file) => file.write_all(bytes).map_err(storage_error)?,
            None => self.memory.extend_from_slice(bytes),
        }
        self.written += bytes.len();
        Ok(())
    }

    pub fn finish(self) -> Result<Payload, &'static str> {
        if self.remaining() != 0 {
            return Err("package_resources_missing");
        }
        let file = self
            .file
            .map(|file| file.into_inner().map_err(|e| storage_error(e.into_error())))
            .transpose()?;
        #[cfg(not(unix))]
        let file = file.map(Mutex::new);
        Ok(Payload {
            memory: self.memory,
            file,
            length: self.written,
        })
    }
}

impl Payload {
    /// Read exactly an announced frame, without reserving memory from its length.
    pub fn receive(
        length: usize,
        mut fill: impl FnMut(&mut [u8]) -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        if length <= CHUNK {
            let mut memory = vec![0; length];
            if length != 0 {
                fill(&mut memory)?;
            }
            return Ok(Self {
                memory,
                file: None,
                length,
            });
        }
        let mut target = Writer::new(length, 0)?;
        let mut scratch = vec![0; CHUNK];
        while target.remaining() != 0 {
            let chunk = &mut scratch[..target.remaining().min(CHUNK)];
            fill(chunk)?;
            target.push(chunk)?;
        }
        target.finish()
    }

    pub fn len(&self) -> usize {
        self.length
    }

    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    pub fn from_reader(
        mut input: impl Read,
        length: usize,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        Self::receive(length, |chunk| {
            check()?;
            input.read_exact(chunk).map_err(|_| "package_unreadable")
        })
    }

    pub fn reader(&self) -> impl Read + '_ {
        PayloadReader {
            payload: self,
            offset: 0,
        }
    }

    pub(crate) fn visit(
        &self,
        mut consume: impl FnMut(&[u8]) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if self.file.is_none() {
            return consume(&self.memory);
        }
        let mut scratch = vec![0; CHUNK];
        let mut input = self.reader();
        loop {
            let count = input.read(&mut scratch).map_err(|_| STORAGE)?;
            if count == 0 {
                return Ok(());
            }
            consume(&scratch[..count])?;
        }
    }

    pub(crate) fn read_exact_at(&self, offset: usize, output: &mut [u8]) -> io::Result<()> {
        let end = offset
            .checked_add(output.len())
            .filter(|end| *end <= self.length)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        match &self.file {
            None => output.copy_from_slice(&self.memory[offset..end]),
            #[cfg(unix)]
            Some(file) => {
                use std::os::unix::fs::FileExt;
                file.read_exact_at(output, offset as u64)?;
            }
            #[cfg(not(unix))]
            Some(file) => {
                use std::io::{Seek, SeekFrom};
                let mut file = file.lock().map_err(|_| io::ErrorKind::Other)?;
                file.seek(SeekFrom::Start(offset as u64))?;
                file.read_exact(output)?;
            }
        }
        Ok(())
    }
}

struct PayloadReader<'a> {
    payload: &'a Payload,
    offset: usize,
}

impl Read for PayloadReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = output.len().min(self.payload.len() - self.offset);
        if count != 0 {
            self.payload
                .read_exact_at(self.offset, &mut output[..count])?;
            self.offset += count;
        }
        Ok(count)
    }
}

pub(crate) fn storage_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => "package_disk_full",
        _ => STORAGE,
    }
}

pub(crate) fn check_space(file: &File, count: usize) -> Result<(), &'static str> {
    #[cfg(any(unix, windows))]
    let available = ekdys_private::files::available_bytes(file).map_err(storage_error)?;
    #[cfg(not(any(unix, windows)))]
    let available = 0;
    require_space(available, count)
}

fn require_space(available: u64, count: usize) -> Result<(), &'static str> {
    (available >= count as u64)
        .then_some(())
        .ok_or("package_disk_full")
}

pub(crate) fn temporary_file() -> io::Result<File> {
    let mut nonce = [0; 16];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| io::ErrorKind::Other)?;
    let path = std::env::temp_dir().join(format!("ekdys-{}", encode_hex(&nonce)));
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        std::fs::remove_file(path)?;
        Ok(file)
    }
    #[cfg(windows)]
    {
        ekdys_private::files::PrivateSecurity::current_user()?.temporary_file(&path)
    }
    #[cfg(not(any(unix, windows)))]
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_checks_use_only_remaining_bytes_and_classify_late_failures() {
        assert_eq!(require_space(0, 0), Ok(()));
        assert_eq!(require_space(128, 128), Ok(()));
        assert_eq!(require_space(127, 128), Err("package_disk_full"));
        for kind in [io::ErrorKind::StorageFull, io::ErrorKind::QuotaExceeded] {
            assert_eq!(storage_error(kind.into()), "package_disk_full");
        }
        assert_eq!(
            storage_error(io::ErrorKind::PermissionDenied.into()),
            STORAGE
        );
    }

    #[test]
    fn snapshots_are_exact_and_bounded_even_after_a_failed_receive() {
        let length = CHUNK * 3 + 17;
        let mut calls = 0;
        let result = Payload::receive(length, |chunk| {
            calls += 1;
            assert!(chunk.len() <= CHUNK);
            if calls == 2 {
                return Err("package_cancelled");
            }
            Ok(())
        });
        assert_eq!(result.err(), Some("package_cancelled"));
        let payload = Payload::receive(length, |chunk| {
            chunk.fill(7);
            Ok(())
        })
        .unwrap();
        assert!(payload.memory.is_empty());
        let mut last = [0; 18];
        payload
            .read_exact_at(length - last.len(), &mut last)
            .unwrap();
        assert_eq!(last, [7; 18]);
        assert!(payload.read_exact_at(length - 17, &mut last).is_err());
        assert!(payload.read_exact_at(usize::MAX, &mut last).is_err());
        #[cfg(target_pointer_width = "64")]
        assert_eq!(
            Payload::receive(MAX_EXACT_BYTES + 1, |_| panic!("unrepresentable")).err(),
            Some("package_length_invalid")
        );
    }
}
