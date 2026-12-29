use super::{Policy, ReadFailure, read_record};
use crate::files::{self, PrivateSecurity};
use ekdys_core::encoding::encode_hex;
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    cell::RefCell,
    fs::{self, File, TryLockError},
    io::{self, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

const LEASE: &str = ".ekdys-private.lock";

pub struct Target<P: Policy> {
    pub directory: File,
    path: PathBuf,
    security: PrivateSecurity,
    lease: RefCell<Option<File>>,
    role: P,
}

impl<P: Policy> Target<P> {
    pub fn open(path: &Path, role: P) -> Result<Self, &'static str> {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| {
                !s.contains(':') && !s.ends_with([' ', '.']) && !s.eq_ignore_ascii_case(LEASE)
            })
            .ok_or_else(|| role.invalid_target())?;
        if !path
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(name.as_bytes())
        {
            return Err(role.invalid_target());
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let security = PrivateSecurity::current_user().map_err(|_| role.unavailable())?;
        let directory =
            files::open_directory(parent, false).map_err(|error| match error.kind() {
                io::ErrorKind::InvalidData => role.invalid_target(),
                _ => role.unavailable(),
            })?;
        if !security.owns(&directory) {
            return Err(role.read_error(ReadFailure::Permissions));
        }
        let root = files::local_ntfs_path(&directory).map_err(|_| role.invalid_target())?;
        Ok(Self {
            directory,
            path: root.join(name),
            security,
            lease: RefCell::new(None),
            role,
        })
    }

    pub fn lock(&self) -> Result<(), &'static str> {
        let mut lease = self.lease.borrow_mut();
        if lease.is_some() {
            return Err(self.role.busy());
        }
        let file = self
            .security
            .open_lease_file(&self.path.with_file_name(LEASE))
            .map_err(|_| self.role.unavailable())?;
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => self.role.busy(),
            TryLockError::Error(_) => self.role.unavailable(),
        })?;
        *lease = Some(file);
        Ok(())
    }

    pub fn release(&self) -> Result<(), &'static str> {
        if let Some(file) = self.lease.take() {
            file.unlock().map_err(|_| self.role.unavailable())?;
        }
        Ok(())
    }

    pub fn exists(&self) -> Result<bool, &'static str> {
        match fs::symlink_metadata(&self.path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(self.role.unavailable()),
        }
    }

    pub fn read(&self) -> Result<(File, String), &'static str> {
        self.read_with_budget(|| Err(ReadFailure::TooLarge))
    }

    /// Compute a larger trusted budget only when the opened record needs it.
    pub fn read_with_budget(
        &self,
        extended: impl FnOnce() -> Result<usize, ReadFailure>,
    ) -> Result<(File, String), &'static str> {
        let file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(files::FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path)
            .map_err(|_| self.role.read_error(ReadFailure::EntryUnavailable))?;
        let metadata = file.metadata().map_err(|_| self.role.unavailable())?;
        if !metadata.is_file()
            || files::is_reparse_point(&metadata)
            || !files::has_single_link(&file)
        {
            return Err(self.role.invalid_target());
        }
        let mut limit = self.role.max_bytes();
        if metadata.len() > limit as u64 {
            limit = extended().map_err(|error| self.role.read_error(error))?;
        }
        read_record(file, limit).map_err(|error| self.role.read_error(error))
    }

    pub fn create_checked(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.publish(bytes, check, false)
    }

    pub fn replace_checked(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.publish(bytes, check, true)
    }

    fn publish(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
        replace: bool,
    ) -> Result<(), &'static str> {
        self.role.validate_write(bytes)?;
        if self.lease.borrow().is_none() || !self.security.owns(&self.directory) {
            return Err(self.role.unavailable());
        }
        let mut nonce = [0; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| self.role.unavailable())?;
        let name = format!(".ekdys-private-{}.pending", encode_hex(&nonce));
        let mut file = self
            .security
            .create_publication_file(&self.path.with_file_name(name))
            .map_err(|_| self.role.unavailable())?;
        let ready = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| self.role.failed(true, false))
            .and_then(|()| check());
        if let Err(code) = ready {
            return Err(if files::delete_owned(&file) {
                code
            } else {
                self.role.failed(false, false)
            });
        }
        let result = if replace {
            files::replace_open_record(&file, &self.path)
        } else {
            files::rename_owned(&file, &self.path, false)
        };
        if let Err(error) = result {
            if !replace && error.kind() == io::ErrorKind::AlreadyExists {
                return Err(if files::delete_owned(&file) {
                    self.role.already_exists()
                } else {
                    self.role.failed(false, false)
                });
            }
            // The handle may already name the published record. Reconcile by digest.
            return Err(self.role.failed(false, true));
        }
        file.sync_all().map_err(|_| self.role.failed(true, true))
    }
}
