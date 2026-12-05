//! App-owned installed packages. This catalog stores public artifacts only.
use crate::packages;
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_core::{JsonObject, Manifest};
use ekdys_package::{Package, source::Origin};
use ekdys_private::publication::{Policy, ReadFailure, Target};
use nix::unistd::geteuid;
use serde_json::{Value, json};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

mod storage;
pub(super) use storage::StorageKind;

const MAX_PACKAGES: usize = 64;

pub(super) struct Library {
    packages: PathBuf,
    retired: PathBuf,
    selection: Target<CatalogPolicy>,
}

const MAX_CATALOG_BYTES: usize = 4608;
const INVALID: &str = "plugin_library_invalid";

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

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    packages: Vec<String>,
}

impl Catalog {
    fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        let JsonObject(catalog): JsonObject<Self> =
            serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if catalog.version != 1
            || catalog.packages.len() > MAX_PACKAGES
            || catalog.packages.iter().enumerate().any(|(index, digest)| {
                parse_hex::<32>(digest).is_none() || catalog.packages[..index].contains(digest)
            })
        {
            return Err(INVALID);
        }
        Ok(catalog)
    }

    fn index(&self, digest: &str) -> Result<usize, &'static str> {
        self.packages
            .iter()
            .position(|selected| selected == digest)
            .ok_or("package_reference_invalid")
    }
}

pub(super) fn approvals_path(root: &Path) -> Result<PathBuf, &'static str> {
    if !root.is_absolute() || root.file_name().is_none() {
        return Err(INVALID);
    }
    private_directory(root)?;
    let directory = root.join("permissions");
    private_directory(&directory)?;
    Ok(directory.join("decisions.enc"))
}

impl Library {
    pub(super) fn requires_approval_custody(&self) -> Result<bool, &'static str> {
        let parent = self
            .packages
            .parent()
            .ok_or("plugin_library_path_invalid")?;
        match fs::symlink_metadata(parent.join("permissions")) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err("gui_permission_state_unavailable"),
        }
    }

    pub(super) fn open(path: &Path) -> Result<Self, &'static str> {
        if !path.is_absolute() || path.file_name().is_none() {
            return Err("plugin_library_path_invalid");
        }
        private_directory(path)?;
        let selection = Target::open(&path.join("catalog.json"), CatalogPolicy)?;
        selection.lock()?;
        let packages = path.join("packages");
        let retired = path.join("retired");
        private_directory(&packages)?;
        private_directory(&retired)?;
        Ok(Self {
            selection,
            packages,
            retired,
        })
    }

    fn catalog(&self) -> Result<Catalog, &'static str> {
        read_catalog(&self.selection)
    }

    pub(super) fn lock_package_change(&self, digest: &str) -> Result<File, &'static str> {
        let directory = open_installed_directory(&self.packages, digest)?;
        directory.try_lock().map_err(|_| "plugin_library_busy")?;
        Ok(directory)
    }

    fn select(
        &self,
        catalog: &Catalog,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let bytes = serde_json::to_vec(catalog).map_err(|_| INVALID)?;
        // The root owner already holds the exclusive library lock. The same
        // durable rename works for both first publication and replacement.
        self.selection.replace_checked(&bytes, check)
    }

    fn selected_manifest(&self, digest: &str) -> Result<Manifest, &'static str> {
        Package::read_installed_metadata(&self.packages.join(digest), digest)
            .map(|(manifest, _)| manifest)
    }

    pub(super) fn origin(&self, digest: &str) -> Result<Origin, &'static str> {
        self.catalog()?.index(digest)?;
        Origin::read_installed(&self.packages.join(digest), digest)
    }

    pub(super) fn list(&self) -> Result<Value, &'static str> {
        let catalog = self.catalog()?;
        let mut items = Vec::with_capacity(catalog.packages.len());
        let mut ids = std::collections::HashSet::new();
        for digest in catalog.packages {
            let manifest = self.selected_manifest(&digest)?;
            if !ids.insert(manifest.id.clone()) {
                return Err(INVALID);
            }
            let can_enable = super::supports_widget(&manifest);
            let mut item = json!({"id":manifest.id, "version":manifest.version, "sha256":digest,
                "canEnable":can_enable, "navigationLabel":manifest.navigation_label().filter(|_| can_enable),
                "navigationLabels":manifest.navigation_labels().filter(|_| can_enable),
                "badgeOrder":manifest.navigation_badge_order().filter(|_| can_enable),
                "serverConnection":manifest.has_server_connection()});
            if ekdys_package::declares_logo(&manifest) {
                item["hasLogo"] = true.into();
            }
            items.push(item);
        }
        Ok(json!({"status":"plugin_list", "plugins":items}))
    }

    pub(super) fn installed_manifest(&self, digest: &str) -> Result<Manifest, &'static str> {
        self.installed_metadata(digest)
            .map(|(manifest, _)| manifest)
    }

    pub(super) fn installed_metadata(
        &self,
        digest: &str,
    ) -> Result<(Manifest, usize), &'static str> {
        self.catalog()?.index(digest)?;
        Package::read_installed_metadata(&self.packages.join(digest), digest)
    }

    pub(super) fn logo(&self, digest: &str) -> Result<Option<Vec<u8>>, &'static str> {
        self.catalog()?.index(digest)?;
        Package::read_installed_logo(&self.packages.join(digest), digest)
    }

    pub(super) fn selected(&self, digest: &str) -> Result<Package, &'static str> {
        self.catalog()?.index(digest)?;
        Package::read_installed(&self.packages.join(digest), digest)
    }

    fn publish(
        &self,
        package: &Package,
        origin: &Origin,
        digest: &str,
        control: &packages::Control<'_>,
    ) -> Result<(), &'static str> {
        let directory = self.packages.join(digest);
        if fs::symlink_metadata(&directory).is_ok() {
            // Only an explicitly selected, byte-identical interrupted publication
            // with the same recorded provenance can be selected on a new attempt.
            Package::read_installed(&directory, digest)?;
            if Origin::read_installed(&directory, digest)? != *origin {
                return Err("package_destination_exists");
            }
            control.check()
        } else {
            package.publish_new(&directory, origin, digest, &|| control.check())
        }
    }

    pub(super) fn install(
        &self,
        package: Package,
        origin: &Origin,
        expected: Option<&str>,
        control: &packages::Control<'_>,
    ) -> Result<(), &'static str> {
        if package.manifest().target != "client" && !super::supports_widget(package.manifest()) {
            return Err("plugin_library_target");
        }
        control.stage(packages::Stage::Verifying)?;
        if let Some(expected) = expected {
            package.require_sha256(expected)?;
        }
        let mut catalog = self.catalog()?;
        for digest in &catalog.packages {
            if self.selected_manifest(digest)?.id == package.manifest().id {
                return Err("plugin_already_installed");
            }
        }
        if catalog.packages.len() == MAX_PACKAGES {
            return Err("plugin_library_limit");
        }
        let digest = encode_hex(package.sha256());
        control.stage(packages::Stage::Installing)?;
        self.publish(&package, origin, &digest, control)?;
        catalog.packages.push(digest);
        self.select(&catalog, &|| control.check())
    }

    pub(super) fn replace(
        &self,
        previous: &str,
        package: &Package,
        origin: &Origin,
        control: &packages::Control<'_>,
        revoke: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let mut catalog = self.catalog()?;
        control.stage(packages::Stage::Verifying)?;
        let index = catalog.index(previous)?;
        let old = self.selected_manifest(previous)?;
        packages::validate_candidate(&old, package.manifest())?;
        let digest = encode_hex(package.sha256());
        if digest == previous || catalog.packages.contains(&digest) {
            return Err("plugin_update_stale");
        }
        control.stage(packages::Stage::Installing)?;
        self.publish(package, origin, &digest, control)?;
        control.check()?;
        revoke()?;
        catalog.packages[index] = digest;
        self.select(&catalog, &|| control.check())?;
        self.retire(previous, &old)
            .map_err(|_| "plugin_update_cleanup_failed")
    }

    pub(super) fn uninstall(&self, digest: &str) -> Result<(), &'static str> {
        let mut catalog = self.catalog()?;
        let index = catalog.index(digest)?;
        let manifest = self.selected_manifest(digest)?;
        catalog.packages.remove(index);
        self.select(&catalog, &|| Ok(()))?;
        self.retire(digest, &manifest)
            .map_err(|_| "plugin_uninstall_cleanup_failed")
    }

    fn retire(&self, digest: &str, manifest: &ekdys_core::Manifest) -> Result<(), &'static str> {
        let installed = self.packages.join(digest);
        let retired = self.retired.join(digest);
        if fs::symlink_metadata(&retired).is_ok() {
            return Err("plugin_uninstall_recovery_required");
        }
        let packages = private_directory(&self.packages)?;
        let retirement = private_directory(&self.retired)?;
        // First remove the install from lookup. Cleanup failure cannot reactivate it.
        fs::rename(&installed, &retired).map_err(|_| "plugin_uninstall_failed")?;
        packages
            .sync_all()
            .and_then(|()| retirement.sync_all())
            .map_err(|_| "plugin_uninstall_unknown")?;
        for name in [
            ekdys_package::PLUGIN_MANIFEST_FILE,
            manifest.entry.filename(),
            "source.json",
            ekdys_core::PLUGIN_RESOURCES_FILE,
        ] {
            if name == ekdys_core::PLUGIN_RESOURCES_FILE && manifest.resources.is_empty() {
                continue;
            }
            fs::remove_file(retired.join(name)).map_err(|_| "plugin_uninstall_cleanup_failed")?;
        }
        fs::remove_dir(&retired)
            .and_then(|()| retirement.sync_all())
            .map_err(|_| "plugin_uninstall_cleanup_failed")
    }
}

fn read_catalog(target: &Target<CatalogPolicy>) -> Result<Catalog, &'static str> {
    if target.exists()? {
        let (_, raw) = target.read()?;
        Catalog::parse(raw.as_bytes())
    } else {
        Ok(Catalog {
            version: 1,
            packages: Vec::new(),
        })
    }
}

fn open_installed_directory(packages: &Path, digest: &str) -> Result<File, &'static str> {
    parse_hex::<32>(digest).ok_or("package_reference_invalid")?;
    open_private_directory(&packages.join(digest))
}

/// The native account process may open a current installation, while the GUI
/// CLI retains exclusive ownership of catalog writes.
pub(super) fn open_workspace(root: &Path, digest: &str) -> Result<(File, Package), &'static str> {
    if !root.is_absolute() || root.file_name().is_none() {
        return Err("plugin_library_path_invalid");
    }
    let target = Target::open(&root.join("catalog.json"), CatalogPolicy)?;
    let packages = root.join("packages");
    open_private_directory(&packages)?;
    let directory = open_installed_directory(&packages, digest)?;
    directory
        .try_lock_shared()
        .map_err(|_| "plugin_library_busy")?;
    read_catalog(&target)?.index(digest)?;
    let package = Package::read_installed(&packages.join(digest), digest)?;
    Ok((directory, package))
}

/// Only the supplied application-owned directory and fixed children are used.
fn private_directory(path: &Path) -> Result<File, &'static str> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("plugin_library_unavailable"),
    }
    open_private_directory(path)
}

fn open_private_directory(path: &Path) -> Result<File, &'static str> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::{SecureRandom, SystemRandom};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let mut nonce = [0; 8];
            SystemRandom::new().fill(&mut nonce).unwrap();
            Self(std::env::temp_dir().join(format!("ekdys-library-{}", encode_hex(&nonce))))
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn catalog_writer_releases_its_lease_even_with_a_duplicate_descriptor() {
        let directory = TestDirectory::new();
        let writer = Library::open(&directory.0).unwrap();
        let _duplicate = writer.selection.directory.try_clone().unwrap();
        assert_eq!(
            Library::open(&directory.0).err(),
            Some("plugin_library_busy")
        );
        drop(writer);
        assert!(Library::open(&directory.0).is_ok());
    }

    #[test]
    fn installation_order_survives_library_reopen() {
        let directory = TestDirectory::new();
        let bridge = Library::open(&directory.0).unwrap();
        let acquire = packages::Control::new(&|| false);
        let source = "globalThis.handle = () => null;";
        for id in ["dev.example.zebra", "dev.example.alpha"] {
            let manifest = json!({
                "formatVersion": 1, "id": id, "version": "0.1.1",
                "publisher": "dev.example", "apiVersion": 1, "target": "client",
                "entry": "plugin.js", "permissions": [],
            })
            .to_string();
            let digest = ekdys_package::package_sha256(&manifest, source).unwrap();
            let package = Package::from_parts(&manifest, source.to_owned()).unwrap();
            bridge
                .install(package, &Origin::Local, Some(&digest), &acquire)
                .unwrap();
        }
        drop(bridge);
        let reopened = Library::open(&directory.0).unwrap();
        let list = reopened.list().unwrap();
        let rows = list["plugins"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], "dev.example.zebra");
        assert_eq!(rows[1]["id"], "dev.example.alpha");
        let first = rows[0]["sha256"].as_str().unwrap();
        use std::os::unix::fs::PermissionsExt;
        let installed_manifest = reopened
            .packages
            .join(first)
            .join(ekdys_package::PLUGIN_MANIFEST_FILE);
        fs::set_permissions(&installed_manifest, fs::Permissions::from_mode(0o600)).unwrap();
        let old = reopened.selected(first).unwrap();
        assert_eq!(
            fs::metadata(&installed_manifest).unwrap().mode() & 0o777,
            0o400
        );
        let manifest = serde_json::to_string(old.manifest()).unwrap();
        let updated =
            Package::from_parts(&manifest, "globalThis.handle = () => 1;".into()).unwrap();
        let digest = encode_hex(updated.sha256());
        let candidate = reopened.packages.join(&digest).join("plugin.json");
        let stop_at_selection = || candidate.exists();
        let interrupted = packages::Control::new(&stop_at_selection);
        assert_eq!(
            reopened.replace(first, &updated, &Origin::Local, &interrupted, || panic!(
                "cancelled before revocation"
            )),
            Err("package_cancelled")
        );
        assert!(reopened.selected(first).is_ok());
        assert!(reopened.selected(&digest).is_err());
        assert_eq!(
            reopened.replace(first, &updated, &Origin::Local, &acquire, || Err(
                "gui_permission_state_unavailable"
            )),
            Err("gui_permission_state_unavailable")
        );
        assert!(reopened.selected(first).is_ok());
        assert!(reopened.selected(&digest).is_err());
        reopened
            .replace(first, &updated, &Origin::Local, &acquire, || Ok(()))
            .unwrap();
        assert!(reopened.selected(first).is_err());
        drop(reopened);
        let reopened = Library::open(&directory.0).unwrap();
        assert_eq!(reopened.list().unwrap()["plugins"][0]["sha256"], digest);
        assert_eq!(
            reopened.list().unwrap()["plugins"][1]["id"],
            "dev.example.alpha"
        );
        reopened.uninstall(&digest).unwrap();
        assert_eq!(
            reopened.list().unwrap()["plugins"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}
