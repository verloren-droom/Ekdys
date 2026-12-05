//! A private database directory is leased by one trusted storage owner.
//! SQLite still opens names; cooperating leases do not isolate hostile code
//! running with this owner's effective UID or protect untrusted ancestors.

use crate::Result;
use nix::{
    fcntl::{OFlag, openat},
    sys::stat::Mode,
    unistd::geteuid,
};
use ring::digest::{Context as DigestContext, SHA256};
use std::{
    ffi::{OsStr, OsString},
    fs::{File, Metadata, OpenOptions, TryLockError},
    io::{self, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

pub(crate) struct Location {
    directory: File,
    path: PathBuf,
    sidecars: [OsString; 3],
    identity: Option<(u64, u64)>,
}

fn file_error(error: io::Error) -> &'static str {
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

fn open_private_file(path: &Path) -> Result<(File, Metadata)> {
    open_private_file_if_exists(path)?.ok_or("storage_unavailable")
}

fn open_private_file_if_exists(path: &Path) -> Result<Option<(File, Metadata)>> {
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
    let metadata = file.metadata().map_err(file_error)?;
    private(&metadata, false)?;
    Ok((file, metadata))
}

/// Open only a final name within the directory verified by this operation.
/// This keeps the original read-access and no-follow checks while avoiding
/// repeated traversal of the full absolute parent path for every sidecar.
fn open_private_file_in(directory: &File, name: &OsStr) -> Result<Option<(File, Metadata)>> {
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

fn inspect(path: &Path) -> Result<Metadata> {
    open_private_file(path).map(|(_, metadata)| metadata)
}

fn open_directory(path: &Path) -> Result<(File, Metadata)> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_DIRECTORY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW).bits())
        .open(path)
        .map_err(file_error)?;
    let metadata = directory.metadata().map_err(file_error)?;
    private(&metadata, true)?;
    Ok((directory, metadata))
}

impl Location {
    pub(crate) fn prepare(path: &Path, create: bool) -> Result<Self> {
        Self::prepare_distinct(path, create, None)
    }

    pub(crate) fn prepare_copy(&self, path: &Path) -> Result<Self> {
        Self::prepare_distinct(path, true, Some(self))
    }

    pub(crate) fn prepare_handoff(&self, path: &Path) -> Result<Self> {
        Self::prepare_distinct(path, false, Some(self))
    }

    fn prepare_distinct(path: &Path, create: bool, source: Option<&Self>) -> Result<Self> {
        if path.as_os_str().as_bytes().contains(&0) || path.to_str().is_none() {
            return Err("storage_invalid_target");
        }
        let name = path.file_name().ok_or("storage_invalid_target")?;
        let parent = path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        // Remove ignorable trailing syntax before refusing a final-directory
        // symlink. Keep this original directory open across canonicalization.
        let parent = parent.components().as_path();
        let (directory, _) = open_directory(parent)?;
        let parent = parent.canonicalize().map_err(file_error)?;
        let retained = directory.metadata().map_err(file_error)?;
        let (_, resolved) = open_directory(&parent)?;
        if (retained.dev(), retained.ino()) != (resolved.dev(), resolved.ino()) {
            return Err("storage_invalid_target");
        }
        if let Some(source) = source {
            let source = source.directory.metadata().map_err(file_error)?;
            if (source.dev(), source.ino()) == (retained.dev(), retained.ino()) {
                return Err("storage_invalid_target");
            }
        }
        directory.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => "storage_busy",
            TryLockError::Error(_) => "storage_unavailable",
        })?;
        let path = parent.join(name);
        // Check sidecars before SQLite can open or recover them. We never
        // remove unknown files or adopt a target found through a final link.
        Self::check_sidecars(&path, create)?;
        let identity = if create {
            match path.symlink_metadata() {
                Ok(_) => return Err("storage_exists"),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(file_error(error)),
            }
        } else {
            let metadata = inspect(&path)?;
            Some((metadata.dev(), metadata.ino()))
        };
        let sidecars = ["-wal", "-shm", "-journal"].map(|suffix| {
            let mut sidecar = name.to_owned();
            sidecar.push(suffix);
            sidecar
        });
        Ok(Self {
            directory,
            path,
            sidecars,
            identity,
        })
    }

    /// The caller revalidates its original authorization immediately before
    /// reserving this new file. Later errors never reset or remove it.
    pub(crate) fn create(&mut self) -> Result<()> {
        if self.identity.is_some() {
            return Err("storage_exists");
        }
        Self::check_sidecars(&self.path, true)?;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC).bits())
            .open(&self.path)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    "storage_exists"
                } else {
                    file_error(error)
                }
            })?;
        let metadata = file.metadata().map_err(file_error)?;
        private(&metadata, false)?;
        self.identity = Some((metadata.dev(), metadata.ino()));
        Ok(())
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    fn check_sidecars(path: &Path, creating: bool) -> Result<()> {
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            let sidecar = Path::new(&name);
            // Check the opened file itself. A preceding lstat duplicates this
            // work and does not bind the later open to the inspected name.
            if open_private_file_if_exists(sidecar)?.is_some() && creating {
                return Err("storage_exists");
            }
        }
        Ok(())
    }

    pub(crate) fn verify(&self) -> Result<()> {
        let retained = self.directory.metadata().map_err(file_error)?;
        private(&retained, true)?;
        let parent = self.path.parent().ok_or("storage_invalid_target")?;
        let (directory, current) = open_directory(parent)?;
        if (current.dev(), current.ino()) != (retained.dev(), retained.ino()) {
            return Err("storage_invalid_target");
        }
        let name = self.path.file_name().ok_or("storage_invalid_target")?;
        let (_, metadata) = open_private_file_in(&directory, name)?.ok_or("storage_unavailable")?;
        if Some((metadata.dev(), metadata.ino())) != self.identity {
            return Err("storage_invalid_target");
        }
        for name in &self.sidecars {
            open_private_file_in(&directory, name)?;
        }
        Ok(())
    }

    pub(crate) fn synchronize(&self) -> Result<()> {
        self.verify()?;
        self.directory
            .sync_all()
            .map_err(|_| "storage_initialization_unknown")
    }

    /// Seal the exact main file only after its sole SQLite connection is
    /// explicitly closed. The retained lease excludes cooperating writers;
    /// no-follow, private, single-link and inode checks still apply to this FD.
    /// No sidecar is part of the backup or silently removed by this operation.
    pub(crate) fn backup_hash(&self) -> Result<([u8; 32], u64)> {
        self.verify()
            .map_err(|_| "storage_backup_committed_file_failed")?;
        Self::check_sidecars(&self.path, true)
            .map_err(|_| "storage_backup_committed_file_failed")?;
        let (mut file, before) =
            open_private_file(&self.path).map_err(|_| "storage_backup_committed_file_failed")?;
        if Some((before.dev(), before.ino())) != self.identity {
            return Err("storage_backup_committed_file_failed");
        }
        file.sync_all()
            .map_err(|_| "storage_backup_committed_sync_unknown")?;
        let limit = before
            .len()
            .checked_add(1)
            .ok_or("storage_backup_committed_file_failed")?;
        let mut bounded = file.by_ref().take(limit);
        let mut digest = DigestContext::new(&SHA256);
        let mut buffer = [0; 16 * 1024];
        let mut bytes = 0u64;
        loop {
            let count = bounded
                .read(&mut buffer)
                .map_err(|_| "storage_backup_committed_file_failed")?;
            if count == 0 {
                break;
            }
            bytes = bytes
                .checked_add(count as u64)
                .ok_or("storage_backup_committed_file_failed")?;
            if bytes > before.len() {
                return Err("storage_backup_committed_file_failed");
            }
            digest.update(&buffer[..count]);
        }
        let after = file
            .metadata()
            .map_err(|_| "storage_backup_committed_file_failed")?;
        private(&after, false).map_err(|_| "storage_backup_committed_file_failed")?;
        if bytes != before.len()
            || after.len() != before.len()
            || (after.dev(), after.ino()) != (before.dev(), before.ino())
            || (after.mtime(), after.mtime_nsec()) != (before.mtime(), before.mtime_nsec())
        {
            return Err("storage_backup_committed_file_failed");
        }
        self.verify()
            .map_err(|_| "storage_backup_committed_file_failed")?;
        Self::check_sidecars(&self.path, true)
            .map_err(|_| "storage_backup_committed_file_failed")?;
        self.directory
            .sync_all()
            .map_err(|_| "storage_backup_committed_sync_unknown")?;
        let mut hash = [0; 32];
        hash.copy_from_slice(digest.finish().as_ref());
        Ok((hash, bytes))
    }

    /// Inspect the WAL through the same private regular-file rules as every
    /// sidecar. The caller only needs this when live frames require maintenance.
    pub(crate) fn wal_size(&self) -> Result<u64> {
        let mut path = self.path.as_os_str().to_owned();
        path.push("-wal");
        inspect(Path::new(&path)).map(|metadata| metadata.len())
    }
}
