//! Publish a package relative to held Unix directory handles.

use super::{PENDING_MANIFEST, publication_error};
use crate::PLUGIN_MANIFEST_FILE;
use nix::{
    errno::Errno,
    fcntl::{AtFlags, OFlag, openat},
    sys::stat::{Mode, fstatat, mkdirat},
    unistd::{UnlinkatFlags, geteuid, unlinkat},
};
use std::{
    fs::{File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(super) fn publish(
    mut plan: super::Plan<'_>,
    destination: &Path,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    check()?;
    let name = destination
        .file_name()
        .ok_or("package_destination_invalid")?;
    // Reject trailing dot/slash aliases instead of silently changing a target.
    if destination
        .as_os_str()
        .as_encoded_bytes()
        .last()
        .is_none_or(|b| *b == b'/' || *b == b'.')
    {
        return Err("package_destination_invalid");
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW | nix::libc::O_CLOEXEC)
        .open(parent)
        .map_err(|_| "package_destination_invalid")?;
    let metadata = parent
        .metadata()
        .map_err(|_| "package_publication_failed")?;
    if metadata.uid() != geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
        return Err("package_destination_private_required");
    }
    parent.try_lock().map_err(|_| "package_destination_busy")?;
    // The parent File owns the cooperative lock and all relative names.
    check()?;
    plan.check_destination(&parent)?;
    mkdirat(&parent, name, Mode::S_IRWXU).map_err(|e| {
        if e == Errno::EEXIST {
            "package_destination_exists"
        } else {
            publication_error(e.into())
        }
    })?;
    let directory = open_created_directory(&parent, name)?;
    let mut committed = false;
    let mut created = super::Created::default();
    let result = (|| {
        created.start(&mut plan, &directory)?;
        check()?;
        for (name, content) in plan.files() {
            check()?;
            let readonly = !matches!(content, super::Content::Script | super::Content::Receipt);
            let mut file = File::from(
                openat(
                    &directory,
                    name.as_str(),
                    OFlag::O_WRONLY
                        | OFlag::O_CREAT
                        | OFlag::O_EXCL
                        | OFlag::O_NOFOLLOW
                        | OFlag::O_CLOEXEC,
                    if readonly {
                        Mode::S_IRUSR
                    } else {
                        Mode::S_IRUSR | Mode::S_IWUSR
                    },
                )
                .map_err(|error| publication_error(error.into()))?,
            );
            created.record(name, &file)?;
            content.publish(&plan, &mut file, check)?;
        }
        directory.sync_all().map_err(publication_error)?;
        check()?;
        publish_manifest(&directory)?;
        committed = true;
        // After the manifest is visible, no cancellation or failed output
        // rolls it back. Durability/cleanup failure is explicitly unknown.
        #[cfg(not(target_os = "android"))]
        unlinkat(&directory, PENDING_MANIFEST, UnlinkatFlags::NoRemoveDir)
            .map_err(|_| "package_publication_unknown")?;
        directory
            .sync_all()
            .and_then(|()| parent.sync_all())
            .map_err(|_| "package_publication_unknown")
    })();
    let result = if result.is_err()
        && !committed
        && !created.cleanup(&directory, || remove_directory(&parent, name, &directory))
    {
        Err("package_publication_cleanup_failed")
    } else {
        result
    };
    // Release the cooperative lock even if a concurrent exec briefly
    // retains the open file description before close-on-exec.
    drop(created);
    let released = parent.unlock();
    result?;
    released.map_err(|_| "package_publication_unknown")
}

// Capture the new directory's identity without allocating a descriptor. A
// failed open (including EMFILE) must not block a later install of this digest.
fn open_created_directory(parent: &File, name: &std::ffi::OsStr) -> Result<File, &'static str> {
    let stat = fstatat(parent, name, AtFlags::AT_SYMLINK_NOFOLLOW)
        .map_err(|_| super::ownership::CLEANUP)?;
    if stat.st_mode & nix::libc::S_IFMT != nix::libc::S_IFDIR
        || stat.st_uid != geteuid().as_raw()
        || stat.st_mode & 0o077 != 0
    {
        return Err(super::ownership::CLEANUP);
    }
    #[allow(clippy::unnecessary_cast)]
    let id = (stat.st_dev as u64, stat.st_ino as u64);
    let flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    match openat(parent, name, flags, Mode::empty()) {
        Ok(fd) => {
            let file = File::from(fd);
            let meta = file.metadata().map_err(|_| super::ownership::CLEANUP)?;
            if (meta.dev(), meta.ino()) != id {
                return Err(super::ownership::CLEANUP);
            }
            Ok(file)
        }
        Err(error) => {
            if unlink_owned(parent, name, id, UnlinkatFlags::RemoveDir) && parent.sync_all().is_ok()
            {
                Err(publication_error(error.into()))
            } else {
                Err(super::ownership::CLEANUP)
            }
        }
    }
}

fn publish_manifest(directory: &File) -> Result<(), &'static str> {
    #[cfg(target_os = "android")]
    let published = rustix::fs::renameat_with(
        directory,
        PENDING_MANIFEST,
        directory,
        PLUGIN_MANIFEST_FILE,
        rustix::fs::RenameFlags::NOREPLACE,
    );
    #[cfg(not(target_os = "android"))]
    let published = nix::unistd::linkat(
        directory,
        PENDING_MANIFEST,
        directory,
        PLUGIN_MANIFEST_FILE,
        AtFlags::empty(),
    );
    published.map_err(|error| publication_error(error.into()))
}

pub(super) fn create_record(parent: &File, name: &str) -> std::io::Result<File> {
    Ok(File::from(openat(
        parent,
        name,
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::S_IRUSR | Mode::S_IWUSR,
    )?))
}

pub(super) fn remove_directory(parent: &File, name: &std::ffi::OsStr, directory: &File) -> bool {
    directory.metadata().is_ok_and(|owner| {
        unlink_owned(
            parent,
            name,
            (owner.dev(), owner.ino()),
            UnlinkatFlags::RemoveDir,
        )
    }) && parent.sync_all().is_ok()
}

pub(super) fn remove_member(directory: &File, name: &str, owner: &super::ownership::Id) -> bool {
    let stat = match fstatat(directory, name, AtFlags::AT_SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::ENOENT) => return true,
        Err(_) => return false,
    };
    if stat.st_mode & nix::libc::S_IFMT != nix::libc::S_IFREG || stat.st_uid != geteuid().as_raw() {
        return false;
    }
    let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
    let Ok(fd) = openat(directory, name, flags, Mode::empty()) else {
        return false;
    };
    let file = File::from(fd);
    let Ok(meta) = file.metadata() else {
        return false;
    };
    // Interruption between linkat and unlinkat can leave both manifest names.
    if meta.nlink() != 1
        && !(name == PENDING_MANIFEST
            && meta.nlink() == 2
            && fstatat(
                directory,
                PLUGIN_MANIFEST_FILE,
                AtFlags::AT_SYMLINK_NOFOLLOW,
            )
            .is_ok_and(|other| other.st_dev == stat.st_dev && other.st_ino == stat.st_ino))
    {
        return false;
    }
    super::ownership::identity(&file).is_ok_and(|current| current == *owner)
        && unlink_file(directory, name, &file)
}

pub(super) fn unlink_file(parent: &File, name: &str, file: &File) -> bool {
    file.metadata().is_ok_and(|meta| {
        unlink_owned(
            parent,
            name.as_ref(),
            (meta.dev(), meta.ino()),
            UnlinkatFlags::NoRemoveDir,
        )
    })
}

fn unlink_owned(
    parent: &File,
    name: &std::ffi::OsStr,
    owner: (u64, u64),
    flags: UnlinkatFlags,
) -> bool {
    let current = fstatat(parent, name, AtFlags::AT_SYMLINK_NOFOLLOW);
    #[allow(clippy::unnecessary_cast)]
    let same = matches!(current, Ok(stat) if owner == (stat.st_dev as u64, stat.st_ino as u64));
    same && unlinkat(parent, name, flags).is_ok()
}
