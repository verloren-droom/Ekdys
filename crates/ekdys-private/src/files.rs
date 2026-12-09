//! Bounded files for trusted application owners, not a confined file API.
//!
//! Ancestor paths and concurrent edits of public files remain the operator's
//! responsibility. Private permissions are checked before using a private file.

use std::{
    fs::{self, File, Metadata},
    io::Read,
    path::Path,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    Unavailable,
    Invalid,
    Permissions,
    Unsupported,
}

#[cfg(windows)]
pub const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

#[cfg(windows)]
pub fn is_reparse_point(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;

#[cfg(windows)]
pub use windows::{PrivateSecurity, has_private_access, has_single_link};

/// Open a public regular file with no final symbolic link or reparse point.
/// The caller owns the read budget and any verification of the bytes.
pub fn open_public(path: &Path) -> Result<(File, Metadata), ReadError> {
    open_regular(path, regular_file)
}

/// Read one regular file, validating the path and the opened object.
pub fn read(path: &Path, limit: usize, private: bool) -> Result<Vec<u8>, ReadError> {
    if private && !cfg!(unix) {
        return Err(ReadError::Unsupported);
    }
    let read_limit = limit.checked_add(1).ok_or(ReadError::Invalid)?;
    let (file, metadata) = open_regular(path, |meta| validate(meta, limit, private))?;
    read_verified(&file, &metadata, read_limit, private)
}

fn open_regular(
    path: &Path,
    validate: impl Fn(&Metadata) -> Result<(), ReadError>,
) -> Result<(File, Metadata), ReadError> {
    if !cfg!(unix) && !cfg!(windows) {
        return Err(ReadError::Unsupported);
    }
    validate(&fs::symlink_metadata(path).map_err(|_| ReadError::Unavailable)?)?;
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Avoid waiting for a writer if the path is replaced with a FIFO.
        options.custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOFOLLOW | nix::libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(open_error)?;
    let metadata = file.metadata().map_err(|_| ReadError::Unavailable)?;
    validate(&metadata)?;
    Ok((file, metadata))
}

fn open_error(error: std::io::Error) -> ReadError {
    match error.raw_os_error() {
        #[cfg(unix)]
        Some(nix::libc::ELOOP) => ReadError::Invalid,
        _ => ReadError::Unavailable,
    }
}

fn regular_file(metadata: &Metadata) -> Result<(), ReadError> {
    if !metadata.is_file() {
        return Err(ReadError::Invalid);
    }
    #[cfg(windows)]
    if is_reparse_point(metadata) {
        return Err(ReadError::Invalid);
    }
    Ok(())
}

fn validate(metadata: &Metadata, limit: usize, private: bool) -> Result<(), ReadError> {
    regular_file(metadata)?;
    if metadata.len() > limit as u64 {
        return Err(ReadError::Invalid);
    }
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(ReadError::Permissions);
        }
    }
    #[cfg(not(unix))]
    if private {
        return Err(ReadError::Unsupported);
    }
    Ok(())
}

/// Borrow a regular file after validating the same open object.
/// The caller retains the handle for any subsequent synchronization.
#[cfg(unix)]
pub fn read_opened(file: &File, limit: usize, private: bool) -> Result<Vec<u8>, ReadError> {
    let read_limit = limit.checked_add(1).ok_or(ReadError::Invalid)?;
    let metadata = file.metadata().map_err(|_| ReadError::Unavailable)?;
    validate(&metadata, limit, private)?;
    read_verified(file, &metadata, read_limit, private)
}

fn read_verified(
    file: &File,
    metadata: &Metadata,
    read_limit: usize,
    private: bool,
) -> Result<Vec<u8>, ReadError> {
    if !private {
        let mut bytes = Vec::new();
        file.take(read_limit as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| ReadError::Unavailable)?;
        return if bytes.len() == read_limit {
            Err(ReadError::Invalid)
        } else {
            Ok(bytes)
        };
    }
    read_private(file, metadata.len() as usize, read_limit)
}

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

#[cfg(test)]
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
