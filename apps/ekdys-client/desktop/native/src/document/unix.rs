use super::*;
use rustix::fs::{
    AtFlags, Mode, OFlags, RenameFlags, open, openat, renameat, renameat_with, statat, unlinkat,
};
use std::{ffi::OsStr, fs::Metadata, os::unix::fs::MetadataExt};

fn supports_metadata(file: &File) -> bool {
    // Linux ACLs are extended attributes. Apple clients coordinate metadata
    // through their native document provider instead of this desktop bridge.
    !cfg!(target_os = "linux") || rustix::fs::flistxattr_query(file) == Ok(0)
}

pub(super) fn can_replace(_: &Path, file: &File, metadata: &Metadata) -> bool {
    // Replacing an inode would drop extended ACLs, attributes and other links.
    metadata.nlink() == 1
        && metadata.uid() == rustix::process::geteuid().as_raw()
        && metadata.mode() & 0o7200 == 0o200
        && supports_metadata(file)
}

fn stage(
    candidate: &Path,
    target: &Path,
    commit: impl FnOnce(&File, &OsStr, &OsStr, &File) -> io::Result<()>,
) -> io::Result<()> {
    let directory = File::from(open(
        target.parent().ok_or(io::ErrorKind::InvalidInput)?,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )?);
    let name = candidate.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let target = target.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let file = File::from(openat(
        &directory,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let result = commit(&directory, name, target, &file);
    if result.is_err()
        && let Ok(pending) = statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW)
        && pending.st_ino == file.metadata()?.ino()
    {
        unlinkat(&directory, name, AtFlags::empty())?;
    }
    result
}

pub(super) fn publish(
    candidate: &Path,
    target: &Path,
    write: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    stage(candidate, target, |dir, name, target, file| {
        write(file)?;
        renameat_with(dir, name, dir, target, RenameFlags::NOREPLACE)?;
        Ok(())
    })
}

pub(super) fn replace(
    candidate: &Path,
    target: &Path,
    data: &[u8],
    expected: &str,
) -> Result<(), &'static str> {
    let original = File::from(
        open(
            target,
            OFlags::RDWR | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| CHANGED)?,
    );
    original.try_lock().map_err(|_| CHANGED)?;
    let metadata = original.metadata().map_err(|_| UNAVAILABLE)?;
    if !metadata.is_file() || !can_replace(target, &original, &metadata) {
        return Err(CHANGED);
    }
    let mut failure = UNAVAILABLE;
    stage(candidate, target, |dir, name, destination, mut file| {
        if file.metadata()?.gid() != metadata.gid() || !supports_metadata(file) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        file.write_all(data)?;
        file.set_permissions(metadata.permissions())?;
        file.sync_all()?;
        failure = CHANGED;
        check_revision(target, expected).map_err(|_| io::ErrorKind::InvalidData)?;
        let current = File::from(openat(
            dir,
            destination,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )?)
        .metadata()?;
        if current.dev() != metadata.dev()
            || current.ino() != metadata.ino()
            || current.mode() != metadata.mode()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        failure = UNKNOWN;
        renameat(dir, name, dir, destination)?;
        dir.sync_all()
    })
    .map_err(|_| failure)
}
