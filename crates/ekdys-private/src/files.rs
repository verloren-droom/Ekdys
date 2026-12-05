//! Bounded files for trusted application owners, not a confined file API.
//!
//! Only Unix opening is implemented. Final symlinks are refused; ancestor paths
//! and concurrent edits of a regular file remain the operator's responsibility.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    Unavailable,
    Invalid,
    Permissions,
    Unsupported,
}

/// Read one regular file, validating both the path entry and the opened object.
/// Nonblocking open prevents a replaced FIFO from waiting for a writer; it is
/// not a deadline for filesystem I/O or a defense against every local race.
#[cfg(unix)]
pub fn read(path: &Path, limit: usize, private: bool) -> Result<Vec<u8>, ReadError> {
    use std::{
        fs::{self, OpenOptions},
        os::unix::fs::OpenOptionsExt,
    };

    limit.checked_add(1).ok_or(ReadError::Invalid)?;
    let metadata = fs::symlink_metadata(path).map_err(|_| ReadError::Unavailable)?;
    validate(&metadata, limit, private)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOFOLLOW)
        .open(path)
        .map_err(|error| {
            if error.raw_os_error() == Some(nix::libc::ELOOP) {
                ReadError::Invalid
            } else {
                ReadError::Unavailable
            }
        })?;
    read_opened(&file, limit, private)
}

#[cfg(unix)]
fn validate(metadata: &std::fs::Metadata, limit: usize, private: bool) -> Result<(), ReadError> {
    use std::os::unix::fs::PermissionsExt;

    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(ReadError::Invalid);
    }
    if private && metadata.permissions().mode() & 0o077 != 0 {
        return Err(ReadError::Permissions);
    }
    Ok(())
}

/// Borrow a regular file after validating the same open object.
/// The caller retains the handle for any subsequent synchronization.
#[cfg(unix)]
pub fn read_opened(
    file: &std::fs::File,
    limit: usize,
    private: bool,
) -> Result<Vec<u8>, ReadError> {
    use std::io::Read;

    let read_limit = limit.checked_add(1).ok_or(ReadError::Invalid)?;
    let metadata = file.metadata().map_err(|_| ReadError::Unavailable)?;
    validate(&metadata, limit, private)?;
    if !private {
        let mut bytes = Vec::new();
        file.take(read_limit as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| ReadError::Unavailable)?;
        return if bytes.len() > limit {
            Err(ReadError::Invalid)
        } else {
            Ok(bytes)
        };
    }
    read_private(file, metadata.len() as usize, read_limit)
}

#[cfg(unix)]
fn read_private(
    mut input: impl std::io::Read,
    measured: usize,
    read_limit: usize,
) -> Result<Vec<u8>, ReadError> {
    use zeroize::Zeroizing;

    let buffer = |capacity| {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(capacity)
            .map_err(|_| ReadError::Unavailable)?;
        bytes.resize(capacity, 0);
        Ok(Zeroizing::new(bytes))
    };
    // The validated length plus an EOF probe covers the normal single allocation.
    // If the file grows, transfer to the final bounded buffer and wipe the first.
    let mut bytes = buffer(measured + 1)?;
    let mut size = 0;
    loop {
        match input.read(&mut bytes[size..]) {
            Ok(0) => {
                bytes.truncate(size);
                return Ok(std::mem::take(&mut *bytes));
            }
            Ok(count) => size += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ReadError::Unavailable),
        }
        if size == read_limit {
            return Err(ReadError::Invalid);
        }
        if size == bytes.len() {
            let mut grown = buffer(read_limit)?;
            grown[..size].copy_from_slice(&bytes);
            bytes = grown;
        }
    }
}

#[cfg(all(unix, test))]
mod tests {
    use super::*;

    #[test]
    fn private_read_sizes_to_the_open_file_and_handles_changes_within_its_limit() {
        let short = read_private(&b"data"[..], 4, 65_537).unwrap();
        assert_eq!(short, b"data");
        assert!(short.capacity() < 65_536);
        for measured in [0, 1, 4, 8] {
            assert_eq!(read_private(&b"data"[..], measured, 9).unwrap(), b"data");
            assert_eq!(
                read_private(&b"12345678"[..], measured, 9).unwrap(),
                b"12345678"
            );
            assert_eq!(
                read_private(&b"123456789"[..], measured, 9),
                Err(ReadError::Invalid)
            );
        }
        assert!(read_private(&b""[..], 0, 1).unwrap().is_empty());
    }
}

#[cfg(not(unix))]
pub fn read(_path: &Path, _limit: usize, _private: bool) -> Result<Vec<u8>, ReadError> {
    Err(ReadError::Unsupported)
}
