//! App-owned installed packages. This catalog stores public artifacts only.
use crate::packages;
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_core::{JsonObject, Manifest};
use ekdys_package::{Package, source::Origin};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(unix)]
#[path = "plugin_library/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "plugin_library/windows.rs"]
mod platform;
#[cfg(unix)]
mod storage;
#[cfg(windows)]
#[path = "plugin_library/storage_windows.rs"]
mod storage;
use platform::{Selection, open_private_directory, private_directory};

const MAX_PACKAGES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StorageKind {
    Data,
    Cache,
}

pub(super) struct Library {
    packages: PathBuf,
    retired: PathBuf,
    selection: Selection,
}

pub(super) struct WorkspaceLease {
    _directory: platform::WorkspaceLease,
}

const MAX_CATALOG_BYTES: usize = 4608;
const INVALID: &str = "plugin_library_invalid";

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

impl StorageKind {
    fn file(self) -> &'static str {
        match self {
            Self::Data => "data.enc",
            Self::Cache => "cache.enc",
        }
    }
}

const MAX_STORAGE_FILE_BYTES: u64 = (9_007_199_254_740_991
    - 2 * (ekdys_core::MAX_MANIFEST_BYTES as u64
        + ekdys_package::MAX_SOURCE_BYTES as u64
        + ekdys_core::MAX_PLUGIN_RESOURCES_BYTES as u64))
    / 2;

#[cfg(unix)]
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
        let mut selection = Selection::open(path)?;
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

    pub(super) fn lock_package_change(&self, digest: &str) -> Result<WorkspaceLease, &'static str> {
        workspace_lease(&self.packages, digest, true)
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
            if !ids.insert(manifest.name.clone()) {
                return Err(INVALID);
            }
            let can_enable = crate::host::widget::supports_widget(&manifest);
            let mut item = json!({"name":manifest.name, "version":manifest.version, "sha256":digest,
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
        package: &Package,
        origin: &Origin,
        expected: Option<&str>,
        control: &packages::Control<'_>,
    ) -> Result<(), &'static str> {
        if package.manifest().target != "client"
            && !crate::host::widget::supports_widget(package.manifest())
        {
            return Err("plugin_library_target");
        }
        control.stage(packages::Stage::Verifying)?;
        if let Some(expected) = expected {
            package.require_sha256(expected)?;
        }
        let mut catalog = self.catalog()?;
        for digest in &catalog.packages {
            if self.selected_manifest(digest)?.name == package.manifest().name {
                return Err("plugin_already_installed");
            }
        }
        if catalog.packages.len() == MAX_PACKAGES {
            return Err("plugin_library_limit");
        }
        let digest = encode_hex(package.sha256());
        control.stage(packages::Stage::Installing)?;
        self.publish(package, origin, &digest, control)?;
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
        let _change = self.lock_package_change(previous)?;
        packages::validate_candidate(
            &old.name,
            &old.target,
            old.repository.as_deref(),
            package.manifest(),
        )?;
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

    pub(super) fn uninstall(
        &self,
        digest: &str,
        revoke: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let mut catalog = self.catalog()?;
        let index = catalog.index(digest)?;
        let manifest = self.selected_manifest(digest)?;
        let _change = self.lock_package_change(digest)?;
        revoke()?;
        catalog.packages.remove(index);
        self.select(&catalog, &|| Ok(()))?;
        self.retire(digest, &manifest)
            .map_err(|_| "plugin_uninstall_cleanup_failed")
    }

    fn retire(&self, digest: &str, manifest: &Manifest) -> Result<(), &'static str> {
        let names = [
            ekdys_package::PLUGIN_MANIFEST_FILE,
            manifest.main.filename(),
            "source.json",
            ekdys_core::PLUGIN_RESOURCES_FILE,
        ];
        let names = if manifest.resources.is_empty() {
            &names[..3]
        } else {
            &names
        };
        platform::retire(
            &self.packages.join(digest),
            &self.retired.join(digest),
            names,
        )
    }
}

fn read_catalog(target: &Selection) -> Result<Catalog, &'static str> {
    target.read()?.map_or_else(
        || {
            Ok(Catalog {
                version: 1,
                packages: Vec::new(),
            })
        },
        |raw| Catalog::parse(&raw),
    )
}

fn workspace_lease(
    packages: &Path,
    digest: &str,
    exclusive: bool,
) -> Result<WorkspaceLease, &'static str> {
    parse_hex::<32>(digest).ok_or("package_reference_invalid")?;
    let directory = platform::workspace_lease(&packages.join(digest), exclusive)?;
    Ok(WorkspaceLease {
        _directory: directory,
    })
}

/// The native account process may open a current installation, while the GUI
/// CLI retains exclusive ownership of catalog writes.
pub(super) fn open_workspace(
    root: &Path,
    digest: &str,
) -> Result<(WorkspaceLease, Package), &'static str> {
    if !root.is_absolute() || root.file_name().is_none() {
        return Err("plugin_library_path_invalid");
    }
    let target = Selection::open(root)?;
    let packages = root.join("packages");
    open_private_directory(&packages)?;
    let lease = workspace_lease(&packages, digest, false)?;
    read_catalog(&target)?.index(digest)?;
    let package = Package::read_installed(&packages.join(digest), digest)?;
    Ok((lease, package))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::{SecureRandom, SystemRandom};

    pub(super) struct TestDirectory(pub(super) PathBuf);

    impl TestDirectory {
        pub(super) fn new() -> Self {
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

    #[cfg(unix)]
    #[test]
    fn catalog_writer_releases_its_lease_even_with_a_duplicate_descriptor() {
        let directory = TestDirectory::new();
        let writer = Library::open(&directory.0).unwrap();
        let _duplicate = writer.selection.directory().try_clone().unwrap();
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
        assert_eq!(
            Library::open(&directory.0).err(),
            Some("plugin_library_busy")
        );
        let acquire = packages::Control::new(&|| false);
        let source = "globalThis.handle = () => null;";
        for id in ["dev.example.zebra", "dev.example.alpha"] {
            let manifest = json!({
                "formatVersion": 1, "name": id, "version": "0.1.1",
                "apiVersion": 1, "target": "client",
                "main": "plugin.js", "permissions": [],
            })
            .to_string();
            let digest = ekdys_package::package_sha256(&manifest, source).unwrap();
            let package = Package::from_parts(&manifest, source.to_owned()).unwrap();
            bridge
                .install(&package, &Origin::Local, Some(&digest), &acquire)
                .unwrap();
        }
        drop(bridge);
        let reopened = Library::open(&directory.0).unwrap();
        let list = reopened.list().unwrap();
        let rows = list["plugins"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["name"], "dev.example.zebra");
        assert_eq!(rows[1]["name"], "dev.example.alpha");
        let first = rows[0]["sha256"].as_str().unwrap();
        let second = rows[1]["sha256"].as_str().unwrap();
        let cancelled_catalog = Catalog {
            version: 1,
            packages: Vec::new(),
        };
        assert_eq!(
            reopened.select(&cancelled_catalog, &|| Err("package_cancelled")),
            Err("package_cancelled")
        );
        assert_eq!(reopened.list().unwrap(), list);
        assert!(fs::read_dir(&directory.0).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".pending")
        }));
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let installed_manifest = reopened
                .packages
                .join(first)
                .join(ekdys_package::PLUGIN_MANIFEST_FILE);
            fs::set_permissions(&installed_manifest, fs::Permissions::from_mode(0o600)).unwrap();
            reopened.selected(first).unwrap();
            assert_eq!(
                fs::metadata(installed_manifest).unwrap().mode() & 0o777,
                0o400
            );
        }
        let old = reopened.selected(first).unwrap();
        assert!(matches!(reopened.origin(first).unwrap(), Origin::Local));
        assert_eq!(
            reopened.installed_manifest(first).unwrap().name,
            "dev.example.zebra"
        );
        assert_eq!(
            reopened.installed_metadata(first).unwrap().0.name,
            "dev.example.zebra"
        );
        assert!(reopened.logo(first).unwrap().is_none());
        let mut next = old.manifest().clone();
        next.author = Some("Example Team".into());
        let manifest = serde_json::to_string(&next).unwrap();
        let updated =
            Package::from_parts(&manifest, "globalThis.handle = () => 1;".into()).unwrap();
        let digest = encode_hex(updated.sha256());
        let candidate = reopened.packages.join(&digest).join("plugin.json");
        let (workspace, opened) = open_workspace(&directory.0, first).unwrap();
        assert_eq!(opened.sha256(), old.sha256());
        let second_workspace = open_workspace(&directory.0, first).unwrap().0;
        let other_workspace = open_workspace(&directory.0, second).unwrap().0;
        assert_eq!(
            reopened.replace(first, &updated, &Origin::Local, &acquire, || panic!(
                "busy workspace must prevent revocation"
            )),
            Err("plugin_library_busy")
        );
        assert!(!candidate.exists());
        drop(workspace);
        assert_eq!(
            reopened.uninstall(first, || panic!("busy workspace must prevent revocation")),
            Err("plugin_library_busy")
        );
        assert_eq!(reopened.list().unwrap(), list);
        drop(second_workspace);
        let change = reopened.lock_package_change(first).unwrap();
        assert_eq!(
            open_workspace(&directory.0, first).err(),
            Some("plugin_library_busy")
        );
        assert_eq!(
            reopened.lock_package_change(first).err(),
            Some("plugin_library_busy")
        );
        assert!(open_workspace(&directory.0, second).is_ok());
        drop(change);
        let missing = directory.0.join("missing-library");
        assert!(open_workspace(&missing, first).is_err());
        assert!(!missing.exists());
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
        drop(other_workspace);
        drop(reopened);
        let reopened = Library::open(&directory.0).unwrap();
        assert_eq!(reopened.list().unwrap()["plugins"][0]["sha256"], digest);
        assert_eq!(
            reopened.list().unwrap()["plugins"][1]["name"],
            "dev.example.alpha"
        );
        reopened.uninstall(&digest, || Ok(())).unwrap();
        assert_eq!(
            reopened.list().unwrap()["plugins"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        reopened.uninstall(second, || Ok(())).unwrap();
        assert_eq!(reopened.list().unwrap()["plugins"], json!([]));
    }
}
