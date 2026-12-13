//! Unix operations for an owned private database directory and its files.

use crate::Result;
use nix::{
    fcntl::{OFlag, openat},
    sys::stat::Mode,
    unistd::geteuid,
};
use std::{
    ffi::OsStr,
    fs::{File, Metadata, OpenOptions, TryLockError},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FileIdentity(u64, u64);

#[inline]
pub(super) fn identity(metadata: &Metadata) -> FileIdentity {
    FileIdentity(metadata.dev(), metadata.ino())
}

pub(super) fn same_modification(before: &Metadata, after: &Metadata) -> bool {
    (before.mtime(), before.mtime_nsec()) == (after.mtime(), after.mtime_nsec())
}

pub(super) fn file_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::PermissionDenied => "storage_permissions",
        _ if matches!(
            error.raw_os_error(),
            Some(nix::libc::ELOOP | nix::libc::ENOTDIR)
        ) =>
        {
            "storage_invalid_target"
        }
        _ => "storage_unavailable",
    }
}

fn private(metadata: &Metadata, directory: bool) -> Result<()> {
    if metadata.uid() != geteuid().as_raw()
        || (directory && !metadata.is_dir())
        || (!directory && (!metadata.is_file() || metadata.nlink() != 1))
    {
        return Err("storage_invalid_target");
    }
    if metadata.mode() & 0o077 != 0 {
        return Err("storage_permissions");
    }
    Ok(())
}

pub(super) fn open_private_file(path: &Path) -> Result<(File, Metadata)> {
    open_private_file_if_exists(path)?.ok_or("storage_unavailable")
}

pub(super) fn open_private_file_if_exists(path: &Path) -> Result<Option<(File, Metadata)>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC).bits())
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(file_error(error)),
    };
    checked_file(file).map(Some)
}

fn checked_file(file: File) -> Result<(File, Metadata)> {
    let metadata = file_info(&file)?;
    Ok((file, metadata))
}

/// Open only a final name within the directory verified by this operation.
/// This keeps the original read-access and no-follow checks while avoiding
/// repeated traversal of the full absolute parent path for every sidecar.
pub(super) fn open_private_file_in(
    directory: &File,
    name: &OsStr,
) -> Result<Option<(File, Metadata)>> {
    let descriptor = match openat(
        directory,
        Path::new(name),
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    ) {
        Ok(descriptor) => descriptor,
        Err(nix::errno::Errno::ENOENT) => return Ok(None),
        Err(error) => return Err(file_error(error.into())),
    };
    checked_file(File::from(descriptor)).map(Some)
}

pub(super) fn inspect(path: &Path) -> Result<Metadata> {
    open_private_file(path).map(|(_, metadata)| metadata)
}

pub(super) fn open_directory(path: &Path) -> Result<(File, Metadata)> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_DIRECTORY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW).bits())
        .open(path)
        .map_err(file_error)?;
    let metadata = directory_info(&directory)?;
    Ok((directory, metadata))
}

pub(super) fn directory_info(directory: &File) -> Result<Metadata> {
    let metadata = directory.metadata().map_err(file_error)?;
    private(&metadata, true)?;
    Ok(metadata)
}

pub(super) struct DirectoryLease(File);

impl DirectoryLease {
    pub(super) fn acquire(directory: File) -> Result<Self> {
        directory.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => "storage_busy",
            TryLockError::Error(_) => "storage_unavailable",
        })?;
        Ok(Self(directory))
    }

    pub(super) fn file(&self) -> &File {
        &self.0
    }
}

impl Drop for DirectoryLease {
    fn drop(&mut self) {
        // A child starting concurrently can briefly share this open file
        // description until exec closes CLOEXEC descriptors. Release the
        // lease now that the storage owner has finished, even in that window.
        let _ = self.0.unlock();
    }
}

pub(super) fn sync_directory(directory: &File) -> io::Result<()> {
    directory.sync_all()
}

pub(super) fn file_info(file: &File) -> Result<Metadata> {
    let metadata = file.metadata().map_err(file_error)?;
    private(&metadata, false)?;
    Ok(metadata)
}

pub(super) fn create_private_file(path: &Path) -> Result<FileIdentity> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC).bits())
        .open(path)
        .map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                "storage_exists"
            } else {
                file_error(error)
            }
        })?;
    Ok(identity(&file_info(&file)?))
}
