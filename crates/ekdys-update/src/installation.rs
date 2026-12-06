//! One directory owner: immutable candidates and one atomic current selection.
use crate::{Release, release};
use ekdys_core::encoding::parse_hex;
use nix::{
    fcntl::{AtFlags, OFlag, openat, readlinkat, renameat},
    sys::stat::{Mode, fstatat, mkdirat},
    unistd::{close, geteuid, symlinkat},
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::{File, OpenOptions, TryLockError},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const IO: &str = "update_io_failed";
const INVALID: &str = "update_installation_invalid";
fn io_error(error: std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::StorageFull => "update_disk_full",
        std::io::ErrorKind::PermissionDenied => "update_permission_denied",
        _ => IO,
    }
}
pub(crate) struct Installation {
    directory: Option<File>,
}
impl Installation {
    pub(crate) fn open(path: &Path, exclusive: bool) -> Result<Self, &'static str> {
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| INVALID)?;
        validate_directory(&directory)?;
        let locked = if exclusive {
            directory.try_lock()
        } else {
            directory.try_lock_shared()
        };
        locked.map_err(|e| match e {
            TryLockError::WouldBlock => "update_installation_busy",
            _ => IO,
        })?;
        Ok(Self {
            directory: Some(directory),
        })
    }
    fn dir(&self) -> &File {
        self.directory.as_ref().expect("live installation")
    }
    pub(crate) fn finish<T>(
        mut self,
        result: Result<T, &'static str>,
        committed: bool,
    ) -> Result<T, &'static str> {
        let directory = self.directory.take().expect("live installation");
        let unlocked = directory.unlock();
        let closed = close(directory);
        if unlocked.is_err() || closed.is_err() {
            Err(
                if committed || result.as_ref().err().is_some_and(|e| e.contains("unknown")) {
                    "update_commit_unknown_cleanup_failed"
                } else {
                    "update_cleanup_failed"
                },
            )
        } else {
            result
        }
    }
    fn pointer(&self) -> Result<Option<String>, &'static str> {
        match readlinkat(self.dir(), "current") {
            Ok(value) => Ok(Some(
                value
                    .to_str()
                    .filter(|s| parse_hex::<32>(s).is_some())
                    .ok_or(INVALID)?
                    .into(),
            )),
            Err(nix::errno::Errno::ENOENT) => Ok(None),
            Err(_) => Err(INVALID),
        }
    }
    fn selected(&self) -> Result<Option<String>, &'static str> {
        match fstatat(self.dir(), "selection", AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(_) => {
                let bytes = read(self.dir(), "selection", 64, false, false)?;
                let hash = std::str::from_utf8(&bytes)
                    .ok()
                    .filter(|s| parse_hex::<32>(s).is_some())
                    .ok_or(INVALID)?;
                Ok(Some(hash.into()))
            }
            Err(nix::errno::Errno::ENOENT) if self.pointer()?.is_none() => Ok(None),
            _ => Err(INVALID),
        }
    }
    pub(crate) fn recovery_required(&self) -> Result<bool, &'static str> {
        Ok(self.selected()? != self.pointer()?)
    }
    pub(crate) fn current(
        &self,
        key: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Option<Release>, &'static str> {
        self.selected()?
            .map(|hash| self.load(&hash, key, false, check))
            .transpose()
    }
    pub(crate) fn load(
        &self,
        hash: &str,
        key: &str,
        fresh: bool,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Release, &'static str> {
        let directory = self.candidate(hash)?;
        let result = (|| {
            check()?;
            let raw = read(
                &directory,
                "release.json",
                release::MAX_RELEASE_BYTES,
                false,
                fresh,
            )?;
            let signature = read(&directory, "release.sig", 128, false, fresh)?;
            let signature = std::str::from_utf8(&signature).map_err(|_| INVALID)?;
            let release = Release::verify(&raw, signature, key, fresh)?;
            if release.hash() != hash {
                return Err(INVALID);
            }
            for artifact in release.files() {
                check()?;
                let bytes = read(&directory, &artifact.name, artifact.bytes, true, fresh)?;
                if !release::matches(&bytes, artifact) {
                    return Err("update_artifact_mismatch");
                }
            }
            if fresh {
                directory
                    .sync_all()
                    .and_then(|()| self.dir().sync_all())
                    .map_err(io_error)?;
            }
            check()?;
            Ok(release)
        })();
        if close(directory).is_err() {
            Err("update_cleanup_failed")
        } else {
            result
        }
    }
    fn candidate(&self, hash: &str) -> Result<File, &'static str> {
        if parse_hex::<32>(hash).is_none() {
            return Err(INVALID);
        }
        let directory: File = openat(
            self.dir(),
            hash,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| INVALID)?
        .into();
        validate_directory(&directory)?;
        Ok(directory)
    }
    pub(crate) fn prepare(
        &self,
        release: &Release,
        fetch: &mut dyn FnMut(&release::Artifact) -> Result<Vec<u8>, &'static str>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        check()?;
        release.require_fresh()?;
        mkdirat(self.dir(), release.hash(), Mode::from_bits_truncate(0o700)).map_err(|e| {
            if e == nix::errno::Errno::EEXIST {
                "update_candidate_exists"
            } else {
                IO
            }
        })?;
        let directory = self.candidate(release.hash())?;
        let result = (|| {
            // Retain even partial candidates for explicit diagnosis; never scan/delete old releases.
            write(&directory, "release.json", release.raw(), false)?;
            write(&directory, "release.sig", release.signature(), false)?;
            for artifact in release.files() {
                check()?;
                release.require_fresh()?;
                let bytes = fetch(artifact)?;
                if !release::matches(&bytes, artifact) {
                    return Err("update_artifact_mismatch");
                }
                write(&directory, &artifact.name, &bytes, true)?;
            }
            directory.sync_all().map_err(|_| IO)?;
            self.dir().sync_all().map_err(|_| IO)?;
            check()?;
            release.require_fresh()
        })();
        if close(directory).is_err() {
            Err("update_cleanup_failed")
        } else {
            result
        }
    }
    pub(crate) fn activate(
        &self,
        release: &Release,
        expected: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        check()?;
        release.require_fresh()?;
        let actual = self.selected()?;
        if actual.as_deref().unwrap_or("none") != expected {
            return Err("update_current_mismatch");
        }
        let mut random = [0; 16];
        SystemRandom::new().fill(&mut random).map_err(|_| IO)?;
        let suffix = ekdys_core::encoding::encode_hex(&random);
        let pointer = format!(".current-{suffix}");
        symlinkat(release.hash(), self.dir(), pointer.as_str())
            .map_err(|_| "update_pointer_prepare_failed")?;
        // Persist the intended selection first. A crash between the two names
        // blocks old startup and exposes explicit forward recovery, never rollback.
        if actual.as_deref() != Some(release.hash()) {
            let temporary = format!(".selection-{suffix}");
            write(self.dir(), &temporary, release.hash().as_bytes(), false)?;
            check()?;
            release.require_fresh()?;
            renameat(self.dir(), temporary.as_str(), self.dir(), "selection")
                .map_err(|_| "update_commit_unknown")?;
            self.dir().sync_all().map_err(|_| "update_commit_unknown")?;
        }
        check()
            .and_then(|()| release.require_fresh())
            .map_err(|_| "update_commit_unknown")?;
        renameat(self.dir(), pointer.as_str(), self.dir(), "current")
            .map_err(|_| "update_commit_unknown")?;
        self.dir().sync_all().map_err(|_| "update_commit_unknown")
    }
}
impl Drop for Installation {
    fn drop(&mut self) {
        if let Some(directory) = &self.directory {
            let _ = directory.unlock();
        }
    }
}
fn validate_directory(file: &File) -> Result<(), &'static str> {
    let m = file.metadata().map_err(|_| IO)?;
    if !m.is_dir() || m.uid() != geteuid().as_raw() || m.mode() & 0o7777 != 0o700 {
        Err(INVALID)
    } else {
        Ok(())
    }
}
fn read(
    directory: &File,
    name: &str,
    limit: usize,
    executable: bool,
    synchronize: bool,
) -> Result<Vec<u8>, &'static str> {
    let file: File = openat(
        directory,
        name,
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| INVALID)?
    .into();
    let result = (|| {
        let m = file.metadata().map_err(|_| IO)?;
        if !m.is_file()
            || m.uid() != geteuid().as_raw()
            || m.nlink() != 1
            || m.mode() & 0o7777 != if executable { 0o700 } else { 0o600 }
        {
            return Err(INVALID);
        }
        let bytes = ekdys_private::files::read_opened(&file, limit, false).map_err(|_| INVALID)?;
        if synchronize {
            file.sync_all().map_err(io_error)?;
        }
        Ok(bytes)
    })();
    if close(file).is_err() {
        Err("update_cleanup_failed")
    } else {
        result
    }
}
fn write(directory: &File, name: &str, bytes: &[u8], executable: bool) -> Result<(), &'static str> {
    let mode = Mode::from_bits_truncate(if executable { 0o700 } else { 0o600 });
    let mut file: File = openat(
        directory,
        name,
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        mode,
    )
    .map_err(|error| {
        if error == nix::errno::Errno::ENOSPC {
            "update_disk_full"
        } else {
            "update_file_create_failed"
        }
    })?
    .into();
    let result = nix::sys::stat::fchmod(&file, mode)
        .map_err(std::io::Error::from)
        .and_then(|()| file.write_all(bytes))
        .and_then(|()| file.sync_all())
        .map_err(io_error);
    let closed = close(file);
    if closed.is_err() {
        Err("update_cleanup_failed")
    } else {
        result
    }
}
/// Verify the selected server and hold its installation lease during launch.
pub fn with_installed_server<T>(
    root: &Path,
    key: &str,
    check: &dyn Fn() -> Result<(), &'static str>,
    launch: impl FnOnce(&Path) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    check()?;
    let installation = Installation::open(root, false)?;
    let result = (|| {
        if installation.recovery_required()? {
            return Err("update_recovery_required");
        }
        let release = installation.current(key, check)?.ok_or(INVALID)?;
        launch(&root.join(release.hash()).join("ekdys-server"))
    })();
    installation.finish(result, false)
}

/// Shared installation lease held across the complete managed program lifetime.
pub struct Running(Option<Installation>);
impl Running {
    pub fn acquire() -> Result<Self, &'static str> {
        let executable = std::fs::canonicalize(std::env::current_exe().map_err(|_| INVALID)?)
            .map_err(|_| INVALID)?;
        Self::at(&executable)
    }
    fn at(executable: &Path) -> Result<Self, &'static str> {
        let Some(candidate) = executable.parent() else {
            return Err(INVALID);
        };
        let Some(hash) = candidate
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| parse_hex::<32>(s).is_some())
        else {
            return Ok(Self(None));
        };
        let root = candidate.parent().ok_or(INVALID)?;
        let installation = Installation::open(root, false)?;
        let result = installation.selected().and_then(|selected| {
            if selected.as_deref() == Some(hash) && !installation.recovery_required()? {
                Ok(())
            } else {
                Err("update_running_version_stale")
            }
        });
        if let Err(error) = result {
            return installation.finish(Err(error), false);
        }
        Ok(Self(Some(installation)))
    }
    pub fn finish<T>(mut self, result: Result<T, &'static str>) -> Result<T, &'static str> {
        if let Some(installation) = self.0.take() {
            installation.finish(result, false)
        } else {
            result
        }
    }
}
#[cfg(test)]
mod tests;
