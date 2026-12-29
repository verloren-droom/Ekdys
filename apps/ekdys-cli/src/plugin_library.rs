//! App-owned installed packages. This catalog stores public artifacts only.
use crate::packages;
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_core::{JsonObject, Manifest};
use ekdys_package::{Installation, Package, source::Origin};
use std::{
    cell::Cell,
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

mod list;
pub(crate) use list::ListCursor;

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

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StorageKind {
    Data,
    Cache,
}

pub(super) struct Library {
    packages: PathBuf,
    records: PathBuf,
    selection: Selection,
    cleanup_pending: Cell<bool>,
    listing: Cell<Option<list::Listing>>,
}

pub(super) struct WorkspaceLease {
    _directory: platform::WorkspaceLease,
}

const INVALID: &str = "plugin_library_invalid";

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    packages: Vec<String>,
}

// The compact encoder writes one quoted SHA-256 and a separator per package.
// Large indexes pay for a directory walk only when the shared JSON budget is too small.
fn catalog_budget(packages: &Path) -> Result<usize, &'static str> {
    let mut bytes = br#"{"version":1,"packages":[]}"#.len() - 1;
    for entry in fs::read_dir(packages).map_err(|_| INVALID)? {
        let entry = entry.map_err(|_| INVALID)?;
        let name = entry.file_name();
        let Some(digest) = name.to_str().filter(|name| parse_hex::<32>(name).is_some()) else {
            continue;
        };
        if entry.file_type().map_err(|_| INVALID)?.is_dir() {
            bytes = bytes.checked_add(digest.len() + 3).ok_or(INVALID)?;
        }
    }
    Ok(bytes.max(ekdys_core::MAX_JSON_BYTES))
}

impl Catalog {
    fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        let JsonObject(catalog): JsonObject<Self> =
            serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        let mut seen = HashSet::new();
        if catalog.version != 1
            || catalog
                .packages
                .iter()
                .any(|digest| parse_hex::<32>(digest).is_none() || !seen.insert(digest))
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

const MAX_STORAGE_FILE_BYTES: u64 = ekdys_core::MAX_SAFE_INTEGER;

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
        let records = path.join("ownership");
        private_directory(&packages)?;
        private_directory(&records)?;
        let library = Self {
            selection,
            packages,
            records,
            cleanup_pending: Cell::new(false),
            listing: Cell::new(None),
        };
        match library.selection.read(&library.packages)? {
            Some(raw) => library.recover(&Catalog::parse(&raw)?),
            None => {
                // Persist an empty selection before the first publication. Missing
                // selection state can never authorize deletion of existing files.
                for path in [&library.packages, &library.records] {
                    if fs::read_dir(path)
                        .map_err(|_| "plugin_library_unavailable")?
                        .next()
                        .is_some()
                    {
                        return Err(INVALID);
                    }
                }
                let empty = Catalog {
                    version: 1,
                    packages: Vec::new(),
                };
                library
                    .selection
                    .create(&serde_json::to_vec(&empty).map_err(|_| INVALID)?)?;
            }
        }
        Ok(library)
    }

    fn catalog(&self) -> Result<Catalog, &'static str> {
        read_catalog(&self.selection, &self.packages)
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
        self.listing.set(None);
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

    fn reconcile(&self) -> Result<Catalog, &'static str> {
        let catalog = self.catalog()?;
        if self.cleanup_pending.get() {
            self.recover(&catalog);
        }
        Ok(catalog)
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

    /// Never enumerate a package's contents to infer ownership. Only a record
    /// from a create-only publication can authorize individual removals.
    fn recover(&self, catalog: &Catalog) {
        let Ok(entries) = fs::read_dir(&self.records) else {
            self.cleanup_pending.set(true);
            return;
        };
        let selected: HashSet<_> = catalog.packages.iter().collect();
        let mut pending = false;
        for entry in entries {
            let Ok(entry) = entry else {
                pending = true;
                continue;
            };
            let Ok(digest) = entry.file_name().into_string() else {
                continue;
            };
            if parse_hex::<32>(&digest).is_some() && !selected.contains(&digest) {
                pending |= self.discard(&digest).is_err();
            }
        }
        self.cleanup_pending.set(pending);
    }

    fn discard(&self, digest: &str) -> Result<(), &'static str> {
        let _lease = if self
            .packages
            .join(digest)
            .try_exists()
            .map_err(|_| INVALID)?
        {
            Some(self.lock_package_change(digest)?)
        } else {
            None
        };
        Installation::recover(&self.packages, &self.records, digest)
    }

    fn retirement(&self, digest: &str, manifest: &Manifest) -> Result<Installation, &'static str> {
        Installation::selected(&self.packages, &self.records, digest, manifest)
            .map_err(|_| "plugin_library_cleanup_failed")
    }

    fn retire(&self, owner: Installation) -> Result<(), &'static str> {
        owner.reclaim(&self.packages, &self.records).map_err(|_| {
            self.cleanup_pending.set(true);
            "plugin_library_cleanup_failed"
        })
    }

    fn publish_and_select(
        &self,
        package: &Package,
        origin: &Origin,
        catalog: &Catalog,
        control: &packages::Control<'_>,
        before_commit: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let digest = encode_hex(package.sha256());
        let owner = package
            .publish_in_library(&self.packages, &self.records, origin, &|| control.advance())
            .inspect_err(|error| {
                if *error == "package_publication_cleanup_failed" {
                    self.cleanup_pending.set(true);
                }
            })?;
        let result = control
            .check()
            .and_then(|()| before_commit())
            .and_then(|()| self.select(catalog, &|| control.check()));
        if let Err(error) = result {
            // The new catalog may already be visible after a failed sync.
            // Reconcile before retiring a version and never replay the write.
            if error == "plugin_library_selection_unknown"
                && !self
                    .catalog()
                    .is_ok_and(|selected| !selected.packages.contains(&digest))
            {
                self.cleanup_pending.set(true);
                return Err(error);
            }
            self.retire(owner)?;
        }
        result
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
        let mut catalog = self.reconcile()?;
        for digest in &catalog.packages {
            control.check()?;
            if self.selected_manifest(digest)?.name == package.manifest().name {
                return Err("plugin_already_installed");
            }
        }
        let digest = encode_hex(package.sha256());
        control.stage(packages::Stage::Installing)?;
        catalog.packages.push(digest);
        self.publish_and_select(package, origin, &catalog, control, || Ok(()))
    }

    pub(super) fn replace(
        &self,
        previous: &str,
        package: &Package,
        origin: &Origin,
        control: &packages::Control<'_>,
        revoke: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let mut catalog = self.reconcile()?;
        control.stage(packages::Stage::Verifying)?;
        let index = catalog.index(previous)?;
        let old = self.selected_manifest(previous)?;
        let _change = self.lock_package_change(previous)?;
        let owner = self.retirement(previous, &old)?;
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
        catalog.packages[index] = digest;
        self.publish_and_select(package, origin, &catalog, control, revoke)?;
        self.retire(owner)
            .map_err(|_| "plugin_update_cleanup_failed")
    }

    pub(super) fn uninstall(
        &self,
        digest: &str,
        revoke: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let mut catalog = self.reconcile()?;
        let index = catalog.index(digest)?;
        let old = self.selected_manifest(digest)?;
        let _change = self.lock_package_change(digest)?;
        let owner = self.retirement(digest, &old)?;
        revoke()?;
        catalog.packages.remove(index);
        self.select(&catalog, &|| Ok(())).inspect_err(|error| {
            if *error == "plugin_library_selection_unknown" {
                self.cleanup_pending.set(true);
            }
        })?;
        self.retire(owner)
            .map_err(|_| "plugin_uninstall_cleanup_failed")
    }
}

fn read_catalog(target: &Selection, packages: &Path) -> Result<Catalog, &'static str> {
    Catalog::parse(&target.read(packages)?.ok_or(INVALID)?)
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
    read_catalog(&target, &packages)?.index(digest)?;
    let package = Package::read_installed(&packages.join(digest), digest)?;
    Ok((lease, package))
}

#[cfg(test)]
mod tests;
