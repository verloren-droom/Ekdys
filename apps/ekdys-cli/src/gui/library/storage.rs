//! Usage and explicit cleanup of private files owned by a selected package.

use super::Library;
use ekdys_core::encoding::parse_hex;
use nix::{
    errno::Errno,
    fcntl::{AtFlags, OFlag, openat},
    sys::stat::{Mode, SFlag, fstatat},
    unistd::{UnlinkatFlags, geteuid, unlinkat},
};
use std::{fs::File, os::unix::fs::MetadataExt};

const UNAVAILABLE: &str = "plugin_storage_unavailable";
const INVALID: &str = "plugin_storage_invalid";
const UNKNOWN: &str = "plugin_storage_clear_unknown";
// Keep the full receipt exact in clients, including an optional cached package.
const MAX_FILE_BYTES: u64 = (9_007_199_254_740_991
    - 2 * (ekdys_core::MAX_MANIFEST_BYTES as u64
        + ekdys_package::MAX_SOURCE_BYTES as u64
        + ekdys_core::MAX_PLUGIN_RESOURCES_BYTES as u64))
    / 2;

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum StorageKind {
    Data,
    Cache,
}

impl StorageKind {
    fn file(self) -> &'static str {
        match self {
            Self::Data => "data.enc",
            Self::Cache => "cache.enc",
        }
    }
}

impl Library {
    /// The caller verifies the installed package and takes its change lock for cleanup.
    pub(in super::super) fn plugin_storage(
        &self,
        digest: &str,
        clear: Option<StorageKind>,
    ) -> Result<(u64, u64), &'static str> {
        parse_hex::<32>(digest).ok_or("package_reference_invalid")?;
        let Some(storage) = private_child(&self.selection.directory, "storage")? else {
            return Ok((0, 0));
        };
        let Some(directory) = private_child(&storage, digest)? else {
            return Ok((0, 0));
        };
        let mut data = record_bytes(&directory, StorageKind::Data.file())?;
        let mut cache = record_bytes(&directory, StorageKind::Cache.file())?;
        if let Some(kind) = clear {
            let selected = match kind {
                StorageKind::Data => &mut data,
                StorageKind::Cache => &mut cache,
            };
            if selected.is_some() {
                unlinkat(&directory, kind.file(), UnlinkatFlags::NoRemoveDir)
                    .map_err(|_| UNKNOWN)?;
                directory.sync_all().map_err(|_| UNKNOWN)?;
                *selected = None;
            }
        }
        Ok((data.unwrap_or(0), cache.unwrap_or(0)))
    }
}

fn private_child(parent: &File, name: &str) -> Result<Option<File>, &'static str> {
    let directory: File = match openat(
        parent,
        name,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd.into(),
        Err(Errno::ENOENT) => return Ok(None),
        Err(Errno::ENOTDIR | Errno::ELOOP) => return Err(INVALID),
        Err(_) => return Err(UNAVAILABLE),
    };
    let metadata = directory.metadata().map_err(|_| UNAVAILABLE)?;
    if metadata.uid() != geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
        return Err(INVALID);
    }
    Ok(Some(directory))
}

fn record_bytes(directory: &File, name: &str) -> Result<Option<u64>, &'static str> {
    let entry = match fstatat(directory, name, AtFlags::AT_SYMLINK_NOFOLLOW) {
        Ok(entry) => entry,
        Err(Errno::ENOENT) => return Ok(None),
        Err(_) => return Err(UNAVAILABLE),
    };
    if SFlag::from_bits_truncate(entry.st_mode) & SFlag::S_IFMT != SFlag::S_IFREG
        || entry.st_nlink != 1
        || entry.st_uid != geteuid().as_raw()
        || entry.st_mode & 0o077 != 0
    {
        return Err(INVALID);
    }
    u64::try_from(entry.st_size)
        .ok()
        .filter(|size| *size <= MAX_FILE_BYTES)
        .map(Some)
        .ok_or(INVALID)
}
