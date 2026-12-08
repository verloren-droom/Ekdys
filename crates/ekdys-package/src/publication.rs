//! Publish admitted public bytes into a new directory, never replace an install.

use crate::{
    INSTALL_RECEIPT_FILE, PLUGIN_MANIFEST_FILE, Package, files::Directory, source::Origin,
};
use ekdys_core::{PLUGIN_RESOURCES_FILE, encoding::encode_hex};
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

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    sha256: String,
    origin: Origin,
}

impl Origin {
    pub fn read_installed(path: &Path, digest: &str) -> Result<Self, &'static str> {
        Self::read_receipt(&Directory::open(path)?, digest)
    }

    pub(super) fn read_receipt(directory: &Directory, digest: &str) -> Result<Self, &'static str> {
        directory.require_private()?;
        let (file, metadata) = directory.open_regular(INSTALL_RECEIPT_FILE, 4096)?;
        if metadata.uid() != geteuid().as_raw()
            || metadata.nlink() != 1
            || metadata.mode() & 0o077 != 0
        {
            return Err("package_receipt_invalid");
        }
        let text = crate::files::read_text(&file, &metadata, 4096)?;
        let ekdys_core::JsonObject(receipt): ekdys_core::JsonObject<Receipt> =
            serde_json::from_str(&text).map_err(|_| "package_receipt_invalid")?;
        if receipt.version != 1 || receipt.sha256 != digest {
            return Err("package_receipt_invalid");
        }
        Ok(receipt.origin)
    }
}

impl Package {
    /// Publish a public built package under a private, current-user-owned parent.
    ///
    /// Only the final no-replace manifest publication makes the package loadable. A
    /// crash can leave an incomplete directory; it is never adopted or removed
    /// automatically. Success does not select a server deployment or grant rights.
    pub fn publish_new(
        &self,
        destination: &Path,
        origin: &Origin,
        expected: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.require_sha256(expected)?;
        self.publish(destination, origin, check)
    }

    fn publish(
        &self,
        destination: &Path,
        origin: &Origin,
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
        let receipt = Receipt {
            version: 1,
            sha256: encode_hex(self.sha256()),
            origin: origin.clone(),
        };
        let receipt = serde_json::to_vec(&receipt).map_err(|_| "package_publication_failed")?;
        let files = [
            (self.manifest.entry.filename(), self.source.as_bytes()),
            (PLUGIN_RESOURCES_FILE, self.resources()),
            (INSTALL_RECEIPT_FILE, receipt.as_slice()),
            ("plugin.pending", self.manifest_text.as_bytes()),
        ];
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
                        if matches!(name, "plugin.pending" | PLUGIN_RESOURCES_FILE) {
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
            unlinkat(&directory, "plugin.pending", UnlinkatFlags::NoRemoveDir)
                .map_err(|_| "package_publication_unknown")?;
            directory
                .sync_all()
                .and_then(|()| parent.sync_all())
                .map_err(|_| "package_publication_unknown")
        })();
        let result =
            if result.is_err() && !committed && !cleanup(&parent, name, &directory, &created) {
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
}

fn publish_manifest(directory: &File) -> Result<(), &'static str> {
    #[cfg(target_os = "android")]
    let published = rustix::fs::renameat_with(
        directory,
        "plugin.pending",
        directory,
        PLUGIN_MANIFEST_FILE,
        rustix::fs::RenameFlags::NOREPLACE,
    );
    #[cfg(not(target_os = "android"))]
    let published = nix::unistd::linkat(
        directory,
        "plugin.pending",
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
