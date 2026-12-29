use super::*;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::json;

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

fn test_package() -> Package {
    let manifest = json!({"formatVersion":1,"name":"dev.example.owned","version":"0.1.1",
        "apiVersion":1,"target":"client","main":"plugin.js","permissions":[]});
    Package::from_parts(
        &manifest.to_string(),
        "globalThis.handle = () => null;".into(),
    )
    .unwrap()
}

#[test]
fn a_missing_catalog_cannot_authorize_reclamation_or_a_new_selection() {
    let root = TestDirectory::new();
    let library = Library::open(&root.0).unwrap();
    let catalog = root.0.join("catalog.json");
    let package = test_package();
    let digest = encode_hex(package.sha256());
    let control = packages::Control::new(&|| false);
    library
        .install(&package, &Origin::Local, None, &control)
        .unwrap();
    let saved = root.0.join("saved");
    fs::rename(&catalog, &saved).unwrap();
    library.cleanup_pending.set(true);
    let list = library.list(1, None);
    assert!(library.packages.join(&digest).join("plugin.json").is_file());
    assert!(library.records.join(&digest).is_file());
    assert_eq!(list, Err(INVALID));
    assert_eq!(
        library.install(&package, &Origin::Local, None, &control),
        Err(INVALID)
    );
    assert_eq!(open_workspace(&root.0, &digest).err(), Some(INVALID));
    drop(library);

    assert_eq!(Library::open(&root.0).err(), Some(INVALID));
    assert!(!catalog.exists());
    fs::rename(saved, catalog).unwrap();
    let reopened = Library::open(&root.0).unwrap();
    assert!(reopened.selected(&digest).is_ok());
    reopened.uninstall(&digest, || Ok(())).unwrap();
}

#[test]
fn initialization_requires_both_publication_directories_to_be_empty() {
    for name in ["packages", "ownership"] {
        let root = TestDirectory::new();
        private_directory(&root.0).unwrap();
        let path = root.0.join(name);
        private_directory(&path).unwrap();
        let entry = path.join("b".repeat(64));
        private_directory(&entry).unwrap();
        assert_eq!(Library::open(&root.0).err(), Some(INVALID));
        assert!(entry.is_dir());
        assert!(!root.0.join("catalog.json").exists());
    }
}

#[test]
fn interrupted_install_is_reclaimed_when_the_next_writer_opens() {
    const ROOT: &str = "EKDYS_TEST_INTERRUPT_INSTALL";
    let package = test_package();
    let digest = encode_hex(package.sha256());
    if let Some(root) = std::env::var_os(ROOT) {
        let library = Library::open(Path::new(&root)).unwrap();
        let stop = || {
            if library.packages.join(&digest).join("plugin.js").exists() {
                // Exit without running destructors, between file commits.
                std::process::exit(81);
            }
            false
        };
        library
            .install(
                &package,
                &Origin::Local,
                None,
                &packages::Control::new(&stop),
            )
            .unwrap();
        panic!("expected interruption");
    }
    let root = TestDirectory::new();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "plugin_library::tests::interrupted_install_is_reclaimed_when_the_next_writer_opens",
        ])
        .env(ROOT, &root.0)
        .status()
        .unwrap();
    assert_eq!(result.code(), Some(81));
    assert!(
        root.0
            .join("packages")
            .join(&digest)
            .join("plugin.js")
            .exists()
    );
    let library = Library::open(&root.0).unwrap();
    assert!(!library.packages.join(&digest).exists());
    assert!(!library.records.join(&digest).exists());
    library
        .install(
            &package,
            &Origin::Local,
            None,
            &packages::Control::new(&|| false),
        )
        .unwrap();
    drop(library);
    let library = Library::open(&root.0).unwrap();
    assert!(library.selected(&digest).is_ok());
    library.uninstall(&digest, || Ok(())).unwrap();
    assert_eq!(fs::read_dir(&library.packages).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&library.records).unwrap().count(), 0);
}

#[test]
fn reclamation_preserves_foreign_entries_and_replaced_files() {
    let root = TestDirectory::new();
    let package = test_package();
    let digest = encode_hex(package.sha256());
    let library = Library::open(&root.0).unwrap();
    let other = library.packages.join("a".repeat(64));
    private_directory(&other).unwrap();
    package
        .publish_in_library(&library.packages, &library.records, &Origin::Local, &|| {
            Ok(())
        })
        .unwrap();
    let script = library.packages.join(&digest).join("plugin.js");
    fs::rename(&script, other.join("moved")).unwrap();
    fs::write(&script, b"other owner").unwrap();
    drop(library);
    let library = Library::open(&root.0).unwrap();
    assert_eq!(library.list(1, None).unwrap()["cleanupPending"], true);
    assert_eq!(fs::read(&script).unwrap(), b"other owner");
    assert!(library.records.join(&digest).exists());
    fs::remove_file(&script).unwrap();
    assert!(
        library
            .list(1, None)
            .unwrap()
            .get("cleanupPending")
            .is_none()
    );
    assert!(!library.records.join(&digest).exists());
    assert!(other.join("moved").exists());
}

#[test]
fn interrupted_cleanup_never_blocks_other_plugins_or_a_busy_workspace() {
    let root = TestDirectory::new();
    let package = test_package();
    let digest = encode_hex(package.sha256());
    let library = Library::open(&root.0).unwrap();
    let control = packages::Control::new(&|| false);
    library
        .install(&package, &Origin::Local, None, &control)
        .unwrap();
    let stale = Package::from_parts(
        &serde_json::to_string(package.manifest()).unwrap(),
        "old".into(),
    )
    .unwrap();
    let old = encode_hex(stale.sha256());
    stale
        .publish_in_library(&library.packages, &library.records, &Origin::Local, &|| {
            Ok(())
        })
        .unwrap();
    let lease = workspace_lease(&library.packages, &old, false).unwrap();
    drop(library);

    let library = Library::open(&root.0).unwrap();
    let list = library.list(1, None).unwrap();
    assert_eq!(list["cleanupPending"], true);
    assert_eq!(list["plugins"][0]["sha256"], digest);
    assert!(library.packages.join(&old).is_dir());
    assert!(library.selected(&digest).is_ok());
    drop(lease);
    assert!(
        library
            .list(1, None)
            .unwrap()
            .get("cleanupPending")
            .is_none()
    );
    assert!(!library.packages.join(&old).exists());
    assert!(!library.records.join(&old).exists());
    library.uninstall(&digest, || Ok(())).unwrap();
}

#[test]
fn installing_again_recovers_a_retired_package_after_the_last_reader_exits() {
    let root = TestDirectory::new();
    let package = test_package();
    let digest = encode_hex(package.sha256());
    let library = Library::open(&root.0).unwrap();
    package
        .publish_in_library(&library.packages, &library.records, &Origin::Local, &|| {
            Ok(())
        })
        .unwrap();
    let reader = workspace_lease(&library.packages, &digest, false).unwrap();
    drop(library);
    let library = Library::open(&root.0).unwrap();
    assert!(library.cleanup_pending.get());
    drop(reader);
    library
        .install(
            &package,
            &Origin::Local,
            None,
            &packages::Control::new(&|| false),
        )
        .unwrap();
    assert!(!library.cleanup_pending.get());
    assert!(library.selected(&digest).is_ok());
    library.uninstall(&digest, || Ok(())).unwrap();
    assert!(!library.records.join(&digest).exists());
}

#[test]
fn a_missing_or_substituted_record_cannot_revoke_or_delete_a_selected_version() {
    let root = TestDirectory::new();
    let library = Library::open(&root.0).unwrap();
    let package = test_package();
    let digest = encode_hex(package.sha256());
    library
        .install(
            &package,
            &Origin::Local,
            None,
            &packages::Control::new(&|| false),
        )
        .unwrap();
    let record = library.records.join(&digest);
    let saved = root.0.join("saved");
    fs::rename(&record, &saved).unwrap();
    for replaced in [false, true] {
        if replaced {
            fs::copy(&saved, &record).unwrap();
        }
        assert_eq!(
            library.uninstall(&digest, || panic!("must validate ownership first")),
            Err("plugin_library_cleanup_failed")
        );
        assert!(library.selected(&digest).is_ok());
    }
    fs::remove_file(&record).unwrap();
    fs::rename(&saved, &record).unwrap();
    library.uninstall(&digest, || Ok(())).unwrap();
}

#[test]
fn incomplete_or_misnamed_members_cannot_revoke_a_selected_package() {
    use ring::digest::{SHA256, digest};
    let root = TestDirectory::new();
    let library = Library::open(&root.0).unwrap();
    let next = test_package();
    let mut manifest = serde_json::to_value(next.manifest()).unwrap();
    let data = b"asset";
    let hash = digest(&SHA256, data);
    manifest["resources"] = json!([{
        "name":"asset", "bytes":data.len(), "sha256":encode_hex(hash.as_ref())
    }]);
    manifest["resourcePacks"] = json!({
        "bytes":ekdys_core::RESOURCE_BLOCK_BYTES,
        "indexSha256":encode_hex(digest(&SHA256, hash.as_ref()).as_ref())
    });
    let package = Package::read_with_resources(
        manifest.to_string(),
        |_| Ok(next.source().to_owned()),
        |writer| {
            writer.receive("resources-0.bin", data.len(), |chunk| {
                chunk.copy_from_slice(data);
                Ok(())
            })
        },
        &|| Ok(()),
    )
    .unwrap();
    let control = packages::Control::new(&|| false);
    library
        .install(&package, &Origin::Local, None, &control)
        .unwrap();
    let id = encode_hex(package.sha256());
    let journal = library.records.join(&id);
    let saved = fs::read(&journal).unwrap();
    let offset = |name: &[u8]| {
        saved
            .windows(name.len())
            .position(|part| part == name)
            .unwrap()
    };
    let truncated = saved[..offset(b"source.json")].to_vec();
    let mut renamed = saved.clone();
    renamed[offset(b"resources-0.bin") + "resources-".len()] = b'1';
    for damaged in [truncated, renamed] {
        fs::write(&journal, damaged).unwrap();
        let revoke = || panic!("must verify every member before revocation");
        assert_eq!(
            library.uninstall(&id, revoke),
            Err("plugin_library_cleanup_failed")
        );
        assert_eq!(
            library.replace(&id, &next, &Origin::Local, &control, revoke),
            Err("plugin_library_cleanup_failed")
        );
        assert!(library.selected(&id).is_ok());
        assert!(!library.packages.join(encode_hex(next.sha256())).exists());
    }
    fs::write(&journal, saved).unwrap();
    library.uninstall(&id, || Ok(())).unwrap();
    assert!(!journal.exists());
    assert!(!library.packages.join(&id).exists());
}

#[test]
fn a_failed_publication_cannot_adopt_an_existing_record() {
    let root = TestDirectory::new();
    let library = Library::open(&root.0).unwrap();
    let package = test_package();
    let digest = encode_hex(package.sha256());
    let owner = package
        .publish_in_library(&library.packages, &library.records, &Origin::Local, &|| {
            Ok(())
        })
        .unwrap();
    // A competing owner moved its directory away but kept its journal.
    let path = library.packages.join(&digest);
    let moved = root.0.join("moved");
    fs::rename(&path, &moved).unwrap();
    let record = library.records.join(&digest);
    let original = fs::read(&record).unwrap();
    let control = packages::Control::new(&|| false);
    assert_eq!(
        library.install(&package, &Origin::Local, None, &control),
        Err("package_destination_exists")
    );
    assert_eq!(fs::read(&record).unwrap(), original);
    assert!(!path.exists());
    fs::rename(moved, path).unwrap();
    owner.reclaim(&library.packages, &library.records).unwrap();
}

#[cfg(unix)]
#[test]
fn recovery_handles_both_manifest_names_but_refuses_a_foreign_hard_link() {
    let root = TestDirectory::new();
    let library = Library::open(&root.0).unwrap();
    let package = test_package();
    let digest = encode_hex(package.sha256());
    package
        .publish_in_library(&library.packages, &library.records, &Origin::Local, &|| {
            Ok(())
        })
        .unwrap();
    let path = library.packages.join(&digest);
    fs::hard_link(path.join("plugin.json"), path.join("plugin.pending")).unwrap();
    let shared = root.0.join("shared");
    fs::hard_link(path.join("plugin.js"), &shared).unwrap();
    drop(library);
    let library = Library::open(&root.0).unwrap();
    assert_eq!(library.list(1, None).unwrap()["cleanupPending"], true);
    assert!(path.join("plugin.js").exists());
    assert!(!path.join("plugin.json").exists());
    assert!(!path.join("plugin.pending").exists());
    assert_eq!(fs::read_to_string(&shared).unwrap(), package.source());
    fs::remove_file(shared).unwrap();
    assert!(
        library
            .list(1, None)
            .unwrap()
            .get("cleanupPending")
            .is_none()
    );
    assert!(!path.exists());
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
    let list = reopened.list(1, None).unwrap();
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
    assert_eq!(reopened.list(1, None).unwrap(), list);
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
    let updated = Package::from_parts(&manifest, "globalThis.handle = () => 1;".into()).unwrap();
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
    assert_eq!(reopened.list(1, None).unwrap(), list);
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
    assert!(!reopened.packages.join(&digest).exists());
    assert!(!reopened.records.join(&digest).exists());
    assert_eq!(
        reopened.replace(first, &updated, &Origin::Local, &acquire, || Err(
            "gui_permission_state_unavailable"
        )),
        Err("gui_permission_state_unavailable")
    );
    assert!(reopened.selected(first).is_ok());
    assert!(reopened.selected(&digest).is_err());
    assert!(!reopened.packages.join(&digest).exists());
    assert!(!reopened.records.join(&digest).exists());
    reopened
        .replace(first, &updated, &Origin::Local, &acquire, || Ok(()))
        .unwrap();
    assert!(reopened.selected(first).is_err());
    drop(other_workspace);
    drop(reopened);
    let reopened = Library::open(&directory.0).unwrap();
    assert_eq!(
        reopened.list(1, None).unwrap()["plugins"][0]["sha256"],
        digest
    );
    assert_eq!(
        reopened.list(1, None).unwrap()["plugins"][1]["name"],
        "dev.example.alpha"
    );
    reopened.uninstall(&digest, || Ok(())).unwrap();
    assert_eq!(
        reopened.list(1, None).unwrap()["plugins"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    reopened.uninstall(second, || Ok(())).unwrap();
    assert_eq!(reopened.list(1, None).unwrap()["plugins"], json!([]));
}
