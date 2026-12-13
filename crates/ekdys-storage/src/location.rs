//! A private database directory is leased by one trusted storage owner.
//! SQLite still opens names. The lease protects cooperating owners in a
//! trusted directory tree.

use crate::Result;
use ring::digest::{Context as DigestContext, SHA256};
use std::{
    ffi::OsString,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[cfg(unix)]
mod unix;
use unix::{
    DirectoryLease, FileIdentity, create_private_file, directory_info, file_error, file_info,
    identity, inspect, open_directory, open_private_file, open_private_file_if_exists,
    open_private_file_in, same_modification, sync_directory,
};

const SIDECAR_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];

pub(crate) struct Location {
    lease: DirectoryLease,
    path: PathBuf,
    sidecars: [OsString; SIDECAR_SUFFIXES.len()],
    identity: Option<FileIdentity>,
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
        if path.to_str().is_none_or(|path| path.contains('\0')) {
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
        if identity(&retained) != identity(&resolved) {
            return Err("storage_invalid_target");
        }
        if let Some(source) = source {
            let source = source.lease.file().metadata().map_err(file_error)?;
            if identity(&source) == identity(&retained) {
                return Err("storage_invalid_target");
            }
        }
        let lease = DirectoryLease::acquire(directory)?;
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
            Some(identity(&metadata))
        };
        let sidecars = SIDECAR_SUFFIXES.map(|suffix| {
            let mut sidecar = name.to_owned();
            sidecar.push(suffix);
            sidecar
        });
        Ok(Self {
            lease,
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
        self.identity = Some(create_private_file(&self.path)?);
        Ok(())
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    fn check_sidecars(path: &Path, creating: bool) -> Result<()> {
        for suffix in SIDECAR_SUFFIXES {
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
        let retained = directory_info(self.lease.file())?;
        let parent = self.path.parent().ok_or("storage_invalid_target")?;
        let (directory, current) = open_directory(parent)?;
        if identity(&current) != identity(&retained) {
            return Err("storage_invalid_target");
        }
        let name = self.path.file_name().ok_or("storage_invalid_target")?;
        let (_, metadata) = open_private_file_in(&directory, name)?.ok_or("storage_unavailable")?;
        if Some(identity(&metadata)) != self.identity {
            return Err("storage_invalid_target");
        }
        for name in &self.sidecars {
            open_private_file_in(&directory, name)?;
        }
        Ok(())
    }

    pub(crate) fn synchronize(&self) -> Result<()> {
        self.verify()?;
        sync_directory(self.lease.file()).map_err(|_| "storage_initialization_unknown")
    }

    /// Seal the exact main file only after its sole SQLite connection is
    /// explicitly closed. The retained lease excludes cooperating writers;
    /// no-follow, private, single-link and identity checks apply to this file.
    /// No sidecar is part of the backup or silently removed by this operation.
    pub(crate) fn backup_hash(&self) -> Result<([u8; 32], u64)> {
        self.verify()
            .map_err(|_| "storage_backup_committed_file_failed")?;
        Self::check_sidecars(&self.path, true)
            .map_err(|_| "storage_backup_committed_file_failed")?;
        let (mut file, before) =
            open_private_file(&self.path).map_err(|_| "storage_backup_committed_file_failed")?;
        if Some(identity(&before)) != self.identity {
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
        let after = file_info(&file).map_err(|_| "storage_backup_committed_file_failed")?;
        if bytes != before.len()
            || after.len() != before.len()
            || identity(&after) != identity(&before)
            || !same_modification(&before, &after)
        {
            return Err("storage_backup_committed_file_failed");
        }
        self.verify()
            .map_err(|_| "storage_backup_committed_file_failed")?;
        Self::check_sidecars(&self.path, true)
            .map_err(|_| "storage_backup_committed_file_failed")?;
        sync_directory(self.lease.file()).map_err(|_| "storage_backup_committed_sync_unknown")?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn dropping_the_location_releases_its_lease_before_a_shared_descriptor_closes() {
        let directory =
            std::env::temp_dir().join(format!("ekdys-storage-lease-{}", std::process::id()));
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                fs::remove_dir(&self.0).unwrap();
            }
        }
        let fixture = Fixture(directory);
        let path = fixture.0.join("records.db");
        let first = Location::prepare(&path, true).unwrap();
        // Model the open file description retained by a child before exec.
        let inherited = first.lease.file().try_clone().unwrap();
        assert_eq!(Location::prepare(&path, true).err(), Some("storage_busy"));
        drop(first);
        let replacement = Location::prepare(&path, true).unwrap();
        drop(inherited);
        assert_eq!(Location::prepare(&path, true).err(), Some("storage_busy"));
        drop(replacement);
        assert!(Location::prepare(&path, true).is_ok());
    }
}
