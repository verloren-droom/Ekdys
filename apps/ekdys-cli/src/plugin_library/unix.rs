use super::{Catalog, INVALID, MAX_CATALOG_BYTES};
use ekdys_private::publication::{Policy, ReadFailure, Target};
use nix::unistd::geteuid;
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(super) struct Selection(Target<CatalogPolicy>);

impl Selection {
    pub(super) fn open(root: &Path) -> Result<Self, &'static str> {
        Target::open(&root.join("catalog.json"), CatalogPolicy).map(Self)
    }

    pub(super) fn directory(&self) -> &File {
        &self.0.directory
    }

    pub(super) fn lock(&mut self) -> Result<(), &'static str> {
        self.0.lock()
    }

    pub(super) fn read(&self) -> Result<Option<Vec<u8>>, &'static str> {
        if self.0.exists()? {
            let (_, raw) = self.0.read()?;
            Ok(Some(raw.into_bytes()))
        } else {
            Ok(None)
        }
    }

    pub(super) fn replace_checked(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.0.replace_checked(bytes, check)
    }
}

#[derive(Clone, Copy)]
struct CatalogPolicy;
impl Policy for CatalogPolicy {
    fn invalid_target(self) -> &'static str {
        INVALID
    }
    fn unavailable(self) -> &'static str {
        "plugin_library_unavailable"
    }
    fn busy(self) -> &'static str {
        "plugin_library_busy"
    }
    fn failed(self, clean: bool, unknown: bool) -> &'static str {
        match (clean, unknown) {
            (_, true) => "plugin_library_selection_unknown",
            (false, false) => "plugin_library_cleanup_failed",
            (true, false) => "plugin_library_unavailable",
        }
    }
    fn already_exists(self) -> &'static str {
        INVALID
    }
    fn read_error(self, _: ReadFailure) -> &'static str {
        INVALID
    }
    fn max_bytes(self) -> usize {
        MAX_CATALOG_BYTES
    }
    fn validate_write(self, bytes: &[u8]) -> Result<(), &'static str> {
        Catalog::parse(bytes).map(|_| ())
    }
}

/// Only the supplied application-owned directory and fixed children are used.
pub(super) fn private_directory(path: &Path) -> Result<File, &'static str> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("plugin_library_unavailable"),
    }
    open_private_directory(path)
}

pub(super) fn open_private_directory(path: &Path) -> Result<File, &'static str> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW | nix::libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| "plugin_library_unavailable")?;
    let metadata = directory
        .metadata()
        .map_err(|_| "plugin_library_unavailable")?;
    if metadata.uid() != geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
        return Err("plugin_library_private_required");
    }
    Ok(directory)
}

pub(super) struct WorkspaceLease(File);

impl Drop for WorkspaceLease {
    fn drop(&mut self) {
        // A parallel Unix spawn can briefly hold a copy until exec even
        // with O_CLOEXEC. Unlocking ends the lease before closing our copy.
        let _ = self.0.unlock();
    }
}

pub(super) fn workspace_lease(
    path: &Path,
    exclusive: bool,
) -> Result<WorkspaceLease, &'static str> {
    let directory = open_private_directory(path)?;
    let result = if exclusive {
        directory.try_lock()
    } else {
        directory.try_lock_shared()
    };
    result.map_err(|_| "plugin_library_busy")?;
    Ok(WorkspaceLease(directory))
}

pub(super) fn retire(installed: &Path, retired: &Path, names: &[&str]) -> Result<(), &'static str> {
    if fs::symlink_metadata(retired).is_ok() {
        return Err("plugin_uninstall_recovery_required");
    }
    let packages = open_private_directory(installed.parent().ok_or(INVALID)?)?;
    let retirement = open_private_directory(retired.parent().ok_or(INVALID)?)?;
    // First remove the install from lookup. Cleanup failure cannot reactivate it.
    fs::rename(installed, retired).map_err(|_| "plugin_uninstall_failed")?;
    packages
        .sync_all()
        .and_then(|()| retirement.sync_all())
        .map_err(|_| "plugin_uninstall_unknown")?;
    for name in names {
        fs::remove_file(retired.join(name)).map_err(|_| "plugin_uninstall_cleanup_failed")?;
    }
    fs::remove_dir(retired)
        .and_then(|()| retirement.sync_all())
        .map_err(|_| "plugin_uninstall_cleanup_failed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_workspace_releases_the_lock_even_while_a_descriptor_copy_exists() {
        let parent = super::super::tests::TestDirectory::new();
        private_directory(&parent.0).unwrap();
        let workspace = workspace_lease(&parent.0, false).unwrap();
        let inherited = workspace.0.try_clone().unwrap();
        assert_eq!(
            workspace_lease(&parent.0, true).err(),
            Some("plugin_library_busy")
        );
        drop(workspace);
        assert!(workspace_lease(&parent.0, true).is_ok());
        drop(inherited);
    }
}
