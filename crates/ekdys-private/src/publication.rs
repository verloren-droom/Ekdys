//! Private file I/O; application owners supply their original error and byte policies.
use crate::files::{self, ReadError};
use std::fs::File;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{Target, open_directory};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Target;

#[derive(Clone, Copy)]
pub enum ReadFailure {
    EntryUnavailable,
    Unavailable,
    InvalidTarget,
    Permissions,
    TooLarge,
    InvalidEncoding,
}
/// Errors and byte limits belong to the caller's existing protocol, never to disk input.
pub trait Policy: Copy {
    fn invalid_target(self) -> &'static str;
    fn unavailable(self) -> &'static str;
    fn busy(self) -> &'static str;
    fn failed(self, cleanup_succeeded: bool, unknown: bool) -> &'static str;
    fn already_exists(self) -> &'static str;
    fn read_error(self, error: ReadFailure) -> &'static str;
    fn max_bytes(self) -> usize;
    fn validate_write(self, bytes: &[u8]) -> Result<(), &'static str>;
    fn removal_errors(self) -> Option<(&'static str, &'static str)> {
        None
    }
    fn exact_directory_mode(self) -> bool {
        false
    }
}

fn read_record(file: File, limit: usize) -> Result<(File, String), ReadFailure> {
    let bytes = files::read_opened(&file, limit, true).map_err(|error| match error {
        ReadError::Unavailable => ReadFailure::Unavailable,
        ReadError::Invalid => ReadFailure::TooLarge,
        ReadError::Permissions => ReadFailure::Permissions,
        ReadError::Unsupported => ReadFailure::InvalidTarget,
    })?;
    let raw = String::from_utf8(bytes).map_err(|_| ReadFailure::InvalidEncoding)?;
    Ok((file, raw))
}
