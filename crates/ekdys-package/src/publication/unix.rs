//! Publish a package relative to held Unix directory handles.

use super::{PENDING_MANIFEST, PLUGIN_RESOURCES_FILE};
use crate::PLUGIN_MANIFEST_FILE;
use nix::{
    errno::Errno,
    fcntl::{AtFlags, OFlag, openat},
    sys::stat::{Mode, fstatat, mkdirat},
    unistd::{UnlinkatFlags, geteuid, unlinkat},
};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(super) fn publish(
    files: [(&str, &[u8]); 4],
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
    mkdirat(&parent, name, Mode::S_IRWXU).map_err(|e| {
        if e == Errno::EEXIST {
            "package_destination_exists"
        } else {
            "package_publication_failed"
        }
    })?;
    let directory = match openat(
        &parent,
        name,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(_) => return Err("package_publication_cleanup_failed"),
    };
    let mut committed = false;
    let mut created = files.map(|_| None);
    let result = (|| {
        check()?;
        for ((name, bytes), slot) in files.into_iter().zip(&mut created) {
            if name == PLUGIN_RESOURCES_FILE && bytes.is_empty() {
                continue;
            }
            check()?;
            let file = File::from(
                openat(
                    &directory,
                    name,
                    OFlag::O_WRONLY
                        | OFlag::O_CREAT
                        | OFlag::O_EXCL
                        | OFlag::O_NOFOLLOW
                        | OFlag::O_CLOEXEC,
                    if matches!(name, PENDING_MANIFEST | PLUGIN_RESOURCES_FILE) {
                        Mode::S_IRUSR
                    } else {
                        Mode::S_IRUSR | Mode::S_IWUSR
                    },
                )
                .map_err(|_| "package_publication_failed")?,
            );
            let (_, file) = slot.insert((name, file));
            file.write_all(bytes)
                .and_then(|()| file.sync_all())
                .map_err(|_| "package_publication_failed")?;
        }
        directory
            .sync_all()
            .map_err(|_| "package_publication_failed")?;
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
    let result = if result.is_err() && !committed && !cleanup(&parent, name, &directory, &created) {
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
    published.map_err(|_| "package_publication_failed")
}

fn cleanup(
    parent: &File,
    name: &std::ffi::OsStr,
    directory: &File,
    created: &[Option<(&str, File)>],
) -> bool {
    let mut ok = true;
    for (name, file) in created.iter().rev().flatten() {
        ok &= unlink_owned(directory, name.as_ref(), file, UnlinkatFlags::NoRemoveDir);
    }
    ok &= unlink_owned(parent, name, directory, UnlinkatFlags::RemoveDir);
    ok &= parent.sync_all().is_ok();
    ok
}

fn unlink_owned(parent: &File, name: &std::ffi::OsStr, owner: &File, flags: UnlinkatFlags) -> bool {
    // Keeping the created handle alive also prevents inode reuse during rollback.
    let own = owner.metadata();
    let current = fstatat(parent, name, AtFlags::AT_SYMLINK_NOFOLLOW);
    // st_dev is signed on macOS and already u64 on Linux.
    #[allow(clippy::unnecessary_cast)]
    let same = matches!((own, current), (Ok(a), Ok(b)) if a.dev() == b.st_dev as u64 && a.ino() == b.st_ino);
    same && unlinkat(parent, name, flags).is_ok()
}
