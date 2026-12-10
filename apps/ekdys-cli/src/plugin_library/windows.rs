use super::{Catalog, INVALID, MAX_CATALOG_BYTES};
use ekdys_core::encoding::encode_hex;
use ekdys_private::files::{
    self, PrivateSecurity, delete_owned, local_ntfs_path, open_directory, open_directory_lease,
    remove_private_file, rename_owned,
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::{self, File, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
};

const UNAVAILABLE: &str = "plugin_library_unavailable";
const UNKNOWN: &str = "plugin_library_selection_unknown";

pub(super) struct Selection {
    root: File,
    path: PathBuf,
    security: PrivateSecurity,
    lock: Option<File>,
}

impl Selection {
    pub(super) fn open(path: &Path) -> Result<Self, &'static str> {
        let security = PrivateSecurity::current_user().map_err(|_| UNAVAILABLE)?;
        let root = open_private_directory_with(path, &security)?;
        let path = local_ntfs_path(&root).map_err(|_| UNAVAILABLE)?;
        Ok(Self {
            root,
            path,
            security,
            lock: None,
        })
    }

    pub(super) fn directory(&self) -> &File {
        &self.root
    }

    pub(super) fn directory_path(&self) -> &Path {
        &self.path
    }

    pub(super) fn lock(&mut self) -> Result<(), &'static str> {
        if self.lock.is_some() {
            return Err("plugin_library_busy");
        }
        let file = self
            .security
            .open_lease_file(&self.path.join("catalog.lock"))
            .map_err(|error| match error.kind() {
                io::ErrorKind::InvalidData => INVALID,
                _ => UNAVAILABLE,
            })?;
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => "plugin_library_busy",
            TryLockError::Error(_) => UNAVAILABLE,
        })?;
        self.lock = Some(file);
        Ok(())
    }

    pub(super) fn read(&self) -> Result<Option<Vec<u8>>, &'static str> {
        let path = self.path.join("catalog.json");
        match fs::symlink_metadata(&path) {
            Ok(_) => files::read(&path, MAX_CATALOG_BYTES, true)
                .map(Some)
                .map_err(|_| INVALID),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(UNAVAILABLE),
        }
    }

    pub(super) fn replace_checked(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if self.lock.is_none() || !self.security.owns(&self.root) {
            return Err(UNAVAILABLE);
        }
        Catalog::parse(bytes)?;
        let mut nonce = [0u8; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| UNAVAILABLE)?;
        let candidate = self
            .path
            .join(format!(".ekdys-private-{}.pending", encode_hex(&nonce)));
        let mut file = self
            .security
            .create_publication_file(&candidate)
            .map_err(|_| UNAVAILABLE)?;
        let result = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| UNAVAILABLE)
            .and_then(|()| check());
        if let Err(code) = result {
            return if delete_owned(&file) {
                Err(code)
            } else {
                Err("plugin_library_cleanup_failed")
            };
        }
        // After an attempted replacement the candidate is retained for explicit
        // reconciliation if Windows cannot confirm the result.
        rename_owned(&file, &self.path.join("catalog.json"), true)
            .and_then(|()| file.sync_all())
            .map_err(|_| UNKNOWN)
    }
}

impl Drop for Selection {
    fn drop(&mut self) {
        if let Some(lock) = self.lock.take() {
            let _ = lock.unlock();
        }
    }
}

fn private_directory_with(path: &Path, security: &PrivateSecurity) -> Result<File, &'static str> {
    match open_directory(path, false) {
        Ok(directory) if security.owns(&directory) => Ok(directory),
        Ok(_) => Err("plugin_library_private_required"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match security.create_directory(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(UNAVAILABLE),
            }
            let directory = open_directory(path, false).map_err(|_| UNAVAILABLE)?;
            if !security.owns(&directory) {
                return Err("plugin_library_private_required");
            }
            Ok(directory)
        }
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            Err("plugin_library_private_required")
        }
        Err(_) => Err(UNAVAILABLE),
    }
}

fn open_private_directory_with(
    path: &Path,
    security: &PrivateSecurity,
) -> Result<File, &'static str> {
    let directory = open_directory(path, false).map_err(directory_error)?;
    if !security.owns(&directory) {
        return Err("plugin_library_private_required");
    }
    Ok(directory)
}

fn directory_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::InvalidData => "plugin_library_private_required",
        io::ErrorKind::WouldBlock => "plugin_library_busy",
        _ => UNAVAILABLE,
    }
}

#[cfg(test)]
pub(super) fn open_private_directory(path: &Path) -> Result<File, &'static str> {
    let security = PrivateSecurity::current_user().map_err(|_| UNAVAILABLE)?;
    open_private_directory_with(path, &security)
}

pub(super) type WorkspaceLease = File;

pub(super) fn workspace_lease(
    path: &Path,
    exclusive: bool,
) -> Result<WorkspaceLease, &'static str> {
    let directory = open_directory_lease(path, exclusive).map_err(directory_error)?;
    if !files::has_private_access(&directory) {
        return Err("plugin_library_private_required");
    }
    Ok(directory)
}

pub(super) fn private_directory(path: &Path) -> Result<File, &'static str> {
    private_directory_with(
        path,
        &PrivateSecurity::current_user().map_err(|_| UNAVAILABLE)?,
    )
}

pub(super) fn retire(installed: &Path, retired: &Path, names: &[&str]) -> Result<(), &'static str> {
    let security = PrivateSecurity::current_user().map_err(|_| UNAVAILABLE)?;
    let parent =
        open_directory(retired.parent().ok_or(INVALID)?, false).map_err(|_| UNAVAILABLE)?;
    if !security.owns(&parent) {
        return Err("plugin_library_private_required");
    }
    let retired = local_ntfs_path(&parent)
        .map_err(|_| UNAVAILABLE)?
        .join(retired.file_name().ok_or(INVALID)?);
    match fs::symlink_metadata(&retired) {
        Ok(_) => return Err("plugin_uninstall_recovery_required"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(UNAVAILABLE),
    }
    let directory = open_directory(installed, true).map_err(|_| UNAVAILABLE)?;
    if !security.owns(&directory) {
        return Err("plugin_library_private_required");
    }
    rename_owned(&directory, &retired, false).map_err(|_| "plugin_uninstall_unknown")?;
    for name in names {
        remove_private_file(&retired.join(name), &security)
            .map_err(|_| "plugin_uninstall_cleanup_failed")?;
    }
    if !delete_owned(&directory) {
        return Err("plugin_uninstall_cleanup_failed");
    }
    Ok(())
}
