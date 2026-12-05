//! Private file I/O; application owners supply their original error and byte policies.
use crate::files::{self, ReadError};
use ekdys_core::encoding::encode_hex;
use nix::{
    errno::Errno,
    fcntl::{AtFlags, OFlag, openat, renameat},
    sys::stat::{Mode, SFlag, fstatat},
    unistd::{UnlinkatFlags, close, geteuid, unlinkat},
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    cell::Cell,
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions, Permissions, TryLockError},
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};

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
pub struct Target<P: Policy> {
    pub directory: File,
    name: OsString,
    role: P,
    locked: Cell<bool>,
}

impl<P: Policy> Drop for Target<P> {
    fn drop(&mut self) {
        if self.locked.get() {
            // Closing only this descriptor can leave the lease held by a
            // duplicate, including a transient fork-before-exec reference.
            // Release only our successful lease, then let File close as usual.
            let _ = self.directory.unlock();
        }
    }
}

impl<P: Policy> Target<P> {
    pub fn open(path: &Path, role: P) -> Result<Self, &'static str> {
        let (parent, name) = target_path(path, role)?;
        Ok(Self {
            directory: open_directory(parent, role)?,
            name: name.to_os_string(),
            role,
            locked: Cell::new(false),
        })
    }

    /// Keep a retained owner lock independent from another target's directory.
    /// Compare opened directory identities, including alternate path spellings.
    /// This only observes the other directory; it never takes a second lock.
    pub fn require_separate_from(&self, path: &Path) -> Result<(), &'static str> {
        let (parent, _) = target_path(path, self.role)?;
        let other = open_directory(parent, self.role)?;
        self.require_separate_directory(&other)
    }

    /// Compare a currently held directory, without reopening it by path.
    pub fn require_separate_directory(&self, other: &File) -> Result<(), &'static str> {
        let own_metadata = self
            .directory
            .metadata()
            .map_err(|_| self.role.unavailable())?;
        let other_metadata = other.metadata().map_err(|_| self.role.unavailable())?;
        if own_metadata.dev() == other_metadata.dev() && own_metadata.ino() == other_metadata.ino()
        {
            return Err(self.role.invalid_target());
        }
        Ok(())
    }

    pub fn lock(&self) -> Result<(), &'static str> {
        self.directory.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => self.role.busy(),
            TryLockError::Error(_) => self.role.unavailable(),
        })?;
        self.locked.set(true);
        Ok(())
    }

    /// Explicit normal-path release; the descriptor remains owned until drop.
    pub fn release(&self) -> Result<(), &'static str> {
        if self.locked.get() {
            self.directory
                .unlock()
                .map_err(|_| self.role.failed(false, false))?;
            self.locked.set(false);
        }
        Ok(())
    }

    pub fn exists(&self) -> Result<bool, &'static str> {
        match fstatat(
            &self.directory,
            self.name.as_os_str(),
            AtFlags::AT_SYMLINK_NOFOLLOW,
        ) {
            Ok(_) => Ok(true),
            Err(Errno::ENOENT) => Ok(false),
            Err(_) => Err(self.role.unavailable()),
        }
    }

    pub fn read(&self) -> Result<(File, String), &'static str> {
        self.read_file()
            .map_err(|error| self.role.read_error(error))
    }

    /// Startup keeps its original file error categories using the same reader.
    pub fn read_for_loading(&self) -> Result<(File, String), &'static str> {
        self.read_file().map_err(|error| match error {
            ReadFailure::EntryUnavailable | ReadFailure::Unavailable => "file_unavailable",
            ReadFailure::Permissions => "secret_file_permissions",
            ReadFailure::InvalidTarget | ReadFailure::TooLarge | ReadFailure::InvalidEncoding => {
                "invalid_file"
            }
        })
    }

    fn read_file(&self) -> Result<(File, String), ReadFailure> {
        let entry = fstatat(
            &self.directory,
            self.name.as_os_str(),
            AtFlags::AT_SYMLINK_NOFOLLOW,
        )
        .map_err(|_| ReadFailure::EntryUnavailable)?;
        if SFlag::from_bits_truncate(entry.st_mode) & SFlag::S_IFMT != SFlag::S_IFREG
            || entry.st_uid != geteuid().as_raw()
            || entry.st_nlink != 1
        {
            return Err(ReadFailure::InvalidTarget);
        }
        if entry.st_mode & 0o077 != 0 {
            return Err(ReadFailure::Permissions);
        }
        let file: File = openat(
            &self.directory,
            self.name.as_os_str(),
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| match error {
            Errno::ELOOP => ReadFailure::InvalidTarget,
            _ => ReadFailure::EntryUnavailable,
        })?
        .into();
        let metadata = file.metadata().map_err(|_| ReadFailure::Unavailable)?;
        if !metadata.is_file() || metadata.uid() != geteuid().as_raw() || metadata.nlink() != 1 {
            return Err(ReadFailure::InvalidTarget);
        }
        if metadata.mode() & 0o077 != 0 {
            return Err(ReadFailure::Permissions);
        }
        let limit = self.role.max_bytes();
        let bytes = files::read_opened(&file, limit, true).map_err(|error| match error {
            ReadError::Unavailable => ReadFailure::Unavailable,
            ReadError::Invalid => ReadFailure::TooLarge,
            ReadError::Permissions => ReadFailure::Permissions,
            ReadError::Unsupported => ReadFailure::InvalidTarget,
        })?;
        let raw = String::from_utf8(bytes).map_err(|_| ReadFailure::InvalidEncoding)?;
        Ok((file, raw))
    }

    pub fn synchronize(&self, file: &File) -> std::io::Result<()> {
        file.sync_all().and_then(|()| self.directory.sync_all())
    }

    /// Only an archive or startup snapshot selected by its owning protocol may
    /// lose its name. That owner verifies the expected ciphertext and separately
    /// authenticates/synchronizes the retained copy before requesting release.
    /// This rechecks the original descriptor and named entry before unlinking;
    /// it is not protection against the same effective user bypassing the lease.
    pub fn remove_verified(&self, file: &File) -> Result<(), &'static str> {
        let (permissions, unknown) = self
            .role
            .removal_errors()
            .ok_or_else(|| self.role.invalid_target())?;
        let metadata = file.metadata().map_err(|_| self.role.unavailable())?;
        let entry = fstatat(
            &self.directory,
            self.name.as_os_str(),
            AtFlags::AT_SYMLINK_NOFOLLOW,
        )
        .map_err(|_| self.role.unavailable())?;
        if !metadata.is_file()
            || metadata.uid() != geteuid().as_raw()
            || metadata.nlink() != 1
            || SFlag::from_bits_truncate(entry.st_mode) & SFlag::S_IFMT != SFlag::S_IFREG
            || entry.st_uid != geteuid().as_raw()
            || entry.st_nlink != 1
            || i128::from(entry.st_dev) != i128::from(metadata.dev())
            || i128::from(entry.st_ino) != i128::from(metadata.ino())
        {
            return Err(self.role.invalid_target());
        }
        if metadata.mode() & 0o077 != 0 || entry.st_mode & 0o077 != 0 {
            return Err(permissions);
        }
        // Once unlink is attempted an error cannot certify that the retained
        // source name still exists. Never recreate it or retry automatically.
        unlinkat(
            &self.directory,
            self.name.as_os_str(),
            UnlinkatFlags::NoRemoveDir,
        )
        .map_err(|_| unknown)?;
        self.directory.sync_all().map_err(|_| unknown)
    }

    pub fn replace(&self, bytes: &[u8]) -> Result<(), &'static str> {
        self.replace_checked(bytes, &|| Ok(()))
    }

    /// Recheck the owning protocol after candidate fsync and before rename.
    /// On refusal, remove only this operation's newly prepared candidate.
    pub fn replace_checked(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let temporary = self.prepare_checked(bytes, check)?;
        // Once replacement is attempted, an error cannot certify no commit.
        if renameat(
            &self.directory,
            temporary.as_str(),
            &self.directory,
            self.name.as_os_str(),
        )
        .is_err()
        {
            return Err(self.clean_error(&temporary, true, true));
        }
        self.directory
            .sync_all()
            .map_err(|_| self.role.failed(true, true))
    }

    /// Install an initial state without ever replacing an existing name.
    pub fn create(&self, bytes: &[u8]) -> Result<(), &'static str> {
        self.create_checked(bytes, &|| Ok(()))
    }

    /// Recheck the owning protocol after candidate fsync, before create-only publication.
    pub fn create_checked(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let temporary = self.prepare_checked(bytes, check)?;
        match self.install_new(&temporary) {
            Ok(()) => {
                #[cfg(target_os = "android")]
                let synchronized = self.directory.sync_all().is_ok();
                #[cfg(not(target_os = "android"))]
                let synchronized = self.cleanup(&temporary, false);
                if synchronized {
                    Ok(())
                } else {
                    Err(self.role.failed(false, true))
                }
            }
            Err(Errno::EEXIST) => {
                if self.cleanup(&temporary, false) {
                    Err(self.role.already_exists())
                } else {
                    Err(self.role.failed(false, false))
                }
            }
            Err(_) => Err(self.clean_error(&temporary, false, true)),
        }
    }

    #[cfg(not(target_os = "android"))]
    fn install_new(&self, temporary: &str) -> Result<(), Errno> {
        nix::unistd::linkat(
            &self.directory,
            temporary,
            &self.directory,
            self.name.as_os_str(),
            AtFlags::empty(),
        )
    }

    #[cfg(target_os = "android")]
    fn install_new(&self, temporary: &str) -> Result<(), Errno> {
        // Android app domains deny hard links to app-private files.
        rustix::fs::renameat_with(
            &self.directory,
            temporary,
            &self.directory,
            self.name.as_os_str(),
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(|error| Errno::from_raw(error.raw_os_error()))
    }

    fn prepare_checked(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<String, &'static str> {
        let temporary = self.prepare(bytes)?;
        if let Err(error) = check() {
            return Err(if self.cleanup(&temporary, false) {
                error
            } else {
                self.role.failed(false, false)
            });
        }
        Ok(temporary)
    }

    fn prepare(&self, bytes: &[u8]) -> Result<String, &'static str> {
        self.role.validate_write(bytes)?;
        let mut random = [0; 16];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| self.role.failed(true, false))?;
        let temporary = format!(".ekdys-private-{}.pending", encode_hex(&random));
        let mut file: File = openat(
            &self.directory,
            temporary.as_str(),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o600),
        )
        .map_err(|_| self.role.failed(true, false))?
        .into();
        // Only this successfully created name may be removed on an error.
        let prepared = file
            .set_permissions(Permissions::from_mode(0o600))
            .and_then(|()| file.write_all(bytes))
            .and_then(|()| file.sync_all());
        // Report delayed close errors before installing the temporary name.
        // Consume the descriptor once, even after write/sync failure; retrying
        // close could act on a descriptor already reused by another owner.
        let closed = close(file);
        if prepared.is_err() || closed.is_err() {
            return Err(self.clean_error(&temporary, false, false));
        }
        Ok(temporary)
    }

    fn clean_error(&self, temporary: &str, allow_missing: bool, unknown: bool) -> &'static str {
        self.role
            .failed(self.cleanup(temporary, allow_missing), unknown)
    }

    fn cleanup(&self, name: &str, allow_missing: bool) -> bool {
        match unlinkat(&self.directory, name, UnlinkatFlags::NoRemoveDir) {
            Ok(()) => self.directory.sync_all().is_ok(),
            Err(Errno::ENOENT) if allow_missing => true,
            Err(_) => false,
        }
    }
}

fn target_path<P: Policy>(path: &Path, role: P) -> Result<(&Path, &OsStr), &'static str> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty()
        || bytes.ends_with(b"/")
        || bytes.ends_with(b"/.")
        || bytes.ends_with(b"/..")
    {
        return Err(role.invalid_target());
    }
    let name = path
        .file_name()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| role.invalid_target())?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    // Do not let link/./file bypass the final-directory symlink refusal.
    Ok((parent.components().as_path(), name))
}

pub fn open_directory<P: Policy>(path: &Path, role: P) -> Result<File, &'static str> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(nix::libc::ELOOP | nix::libc::ENOTDIR) => role.invalid_target(),
            _ => role.unavailable(),
        })?;
    let metadata = directory.metadata().map_err(|_| role.unavailable())?;
    if role.exact_directory_mode()
        && (metadata.uid() != geteuid().as_raw() || metadata.permissions().mode() & 0o777 != 0o700)
    {
        return Err(role.read_error(ReadFailure::Permissions));
    }
    if !metadata.is_dir()
        || metadata.uid() != geteuid().as_raw()
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(role.invalid_target());
    }
    Ok(directory)
}
