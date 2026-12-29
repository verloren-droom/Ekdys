use crate::{
    MAX_LOGO_BYTES, MAX_SOURCE_BYTES, PLUGIN_MANIFEST_FILE, Package, declares_logo, package_sha256,
};
use ekdys_core::{Capability, Consent, Host, HostError, MAX_MANIFEST_BYTES};
use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const MANIFEST: &str = r#"{"formatVersion":1,"name":"dev.test.package","version":"0.1.1","author":"Test Team","apiVersion":1,"target":"server","main":"plugin.js","permissions":[{"capability":"host.echo","scope":"self","purpose":"Synthetic package test","required":true}]}"#;
const SOURCE: &str =
    "globalThis.handle = input => ({ capability: \"host.echo\", payload: input });\n";

#[test]
fn source_acquisition_validates_manifest_before_fetch_and_checks_exact_bytes() {
    for invalid in ["{}".to_owned(), " ".repeat(MAX_MANIFEST_BYTES + 1)] {
        let expected = if invalid.len() > MAX_MANIFEST_BYTES {
            "package_file_rejected"
        } else {
            "invalid_manifest"
        };
        assert_eq!(
            Package::read_with_source(invalid, |_| panic!("source must not be fetched"))
                .unwrap_err(),
            expected
        );
    }
    assert_eq!(
        Package::read_with_source(MANIFEST.into(), |_| Err("source_unavailable")).unwrap_err(),
        "source_unavailable"
    );
    assert_eq!(
        Package::read_with_source(MANIFEST.into(), |_| Ok(" ".repeat(MAX_SOURCE_BYTES + 1)))
            .unwrap_err(),
        "package_file_rejected"
    );
    assert_eq!(
        Package::read_with_source(MANIFEST.into(), |_| Ok(format!("{SOURCE}\n")))
            .unwrap()
            .require_sha256(&package_sha256(MANIFEST, SOURCE).unwrap())
            .unwrap_err(),
        "package_reference_mismatch"
    );
    let mut reads = 0;
    let recovered = Package::read_with_source(MANIFEST.into(), |manifest| {
        reads += 1;
        assert_eq!(manifest.main.filename(), "plugin.js");
        Ok(SOURCE.into())
    })
    .unwrap();
    let original = Package::from_parts(MANIFEST, SOURCE.into()).unwrap();
    assert_eq!(reads, 1);
    assert_eq!(recovered.sha256(), original.sha256());
    assert_eq!(recovered.source(), original.source());
    let mut host = Host::new().unwrap();
    host.install(recovered.manifest().clone()).unwrap();
    assert!(
        host.begin_call(&recovered.manifest().name, Capability::Echo)
            .is_err()
    );
}

pub(crate) struct TestPackage(pub(crate) PathBuf);

impl TestPackage {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let fixture = loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-admission-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => break Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("test directory creation failed: {error}"),
            }
        };
        fixture.restore();
        fixture
    }

    fn restore(&self) {
        fs::write(self.0.join("plugin.json"), MANIFEST).unwrap();
        fs::write(self.0.join("plugin.js"), SOURCE).unwrap();
    }
}

impl Drop for TestPackage {
    fn drop(&mut self) {
        let cleanup = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            cleanup.expect("test directory cleanup failed");
        }
    }
}

#[cfg(unix)]
#[test]
fn descriptor_exhaustion_cannot_leave_a_directory_blocking_reinstallation() {
    use crate::source::Origin;
    use nix::sys::resource::{Resource, getrlimit, setrlimit};
    use std::{cell::Cell, os::unix::fs::PermissionsExt};

    // Process-wide limits must never affect concurrently running tests.
    const CHILD: &str = "EKDYS_TEST_PUBLICATION_NOFILE";
    if std::env::var_os(CHILD).is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::descriptor_exhaustion_cannot_leave_a_directory_blocking_reinstallation",
            ])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(result.success());
        return;
    }
    let root = TestPackage::new();
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).unwrap();
    let path = root.0.join("install");
    let package = Package::from_parts(MANIFEST, SOURCE.into()).unwrap();
    let expected = package_sha256(MANIFEST, SOURCE).unwrap();
    let original = getrlimit(Resource::RLIMIT_NOFILE).unwrap();
    let calls = Cell::new(0);
    let result = package.publish_new(&path, &Origin::Local, &expected, &|| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            // The parent is locked, but no additional handles are available.
            setrlimit(Resource::RLIMIT_NOFILE, 0, original.1).unwrap();
        }
        Ok(())
    });
    setrlimit(Resource::RLIMIT_NOFILE, original.0, original.1).unwrap();
    assert!(!path.exists());
    assert_eq!(result, Err("package_publication_failed"));
    package
        .publish_new(&path, &Origin::Local, &expected, &|| Ok(()))
        .unwrap();
}

#[test]
fn reviewed_snapshots_survive_disk_changes_and_still_require_host_authorization() {
    let expected = package_sha256(MANIFEST, SOURCE).unwrap();
    let fixture = TestPackage::new();
    let original = Package::read(&fixture.0).unwrap();
    let original_hash = *original.sha256();
    let changed_source =
        "globalThis.handle = () => ({ capability: 'host.echo', payload: 'changed' });";
    fs::write(fixture.0.join("plugin.js"), changed_source).unwrap();
    assert_eq!(
        Package::read(&fixture.0).unwrap().require_sha256(&expected),
        Err("package_reference_mismatch")
    );
    assert_eq!(original.source(), SOURCE);
    assert_eq!(*original.sha256(), original_hash);
    assert_eq!(original.manifest().name, "dev.test.package");

    // Every field and raw formatting remains part of the reference fingerprint.
    for changed_manifest in [
        MANIFEST.replace("Synthetic package test", "Changed purpose"),
        MANIFEST.replace("\"required\":true", "\"required\":false"),
        MANIFEST.replace("host.echo", "host.status"),
        MANIFEST.replace("dev.test.package", "dev.test.other"),
        MANIFEST.replace("Test Team", "Other Team"),
        MANIFEST.replace("\"formatVersion\":1", "\"formatVersion\":1.0"),
        MANIFEST.replace("\"apiVersion\":1", "\"apiVersion\":1e0"),
        format!("{MANIFEST}\n"),
    ] {
        assert_eq!(
            Package::from_parts(&changed_manifest, SOURCE.into())
                .unwrap()
                .require_sha256(&expected),
            Err("package_reference_mismatch")
        );
    }
    // A reference fingerprint never bypasses strict manifest validation.
    for invalid_manifest in [
        MANIFEST.replace("\"scope\":\"self\"", "\"scope\":\"other\""),
        MANIFEST.replace("\"version\":\"0.1.1\"", "\"version\":\"0.02.0\""),
        MANIFEST.replace("\"target\":\"server\"", "\"target\":\"unsupported\""),
        MANIFEST.replace("\"main\":\"plugin.js\"", "\"main\":\"../plugin.js\""),
    ] {
        assert_eq!(
            Package::from_parts(&invalid_manifest, SOURCE.into()).unwrap_err(),
            "invalid_manifest"
        );
    }

    let replacement = Package::read(&fixture.0).unwrap();
    assert_eq!(replacement.source(), changed_source);
    assert_ne!(replacement.sha256(), original.sha256());
    // Loading different bytes leaves the previous snapshot intact.
    assert_eq!(original.source(), SOURCE);
    fixture.restore();
    let restored = Package::read(&fixture.0).unwrap();
    assert_eq!(restored.source(), SOURCE);
    assert_eq!(restored.sha256(), original.sha256());

    let mut host = Host::new().unwrap();
    host.install(restored.manifest().clone()).unwrap();
    assert!(matches!(
        host.begin_call(&restored.manifest().name, Capability::Echo),
        Err(HostError::Disabled)
    ));
    host.decide(
        &restored.manifest().name,
        Capability::Echo,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    host.enable(&restored.manifest().name).unwrap();
    let old = host
        .begin_call(&restored.manifest().name, Capability::Echo)
        .unwrap();
    host.decide(
        &restored.manifest().name,
        Capability::Echo,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    assert_eq!(
        host.finish_call(&restored.manifest().name, old, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    assert!(Package::read(&fixture.0).is_ok());
    assert_eq!(
        host.enable(&restored.manifest().name),
        Err(HostError::PermissionDenied)
    );
    host.decide(
        &restored.manifest().name,
        Capability::Echo,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    host.enable(&restored.manifest().name).unwrap();
    let fresh = host
        .begin_call(&restored.manifest().name, Capability::Echo)
        .unwrap();
    host.finish_call(&restored.manifest().name, fresh, Capability::Echo)
        .unwrap();
}

#[test]
fn unreadable_malformed_and_nonregular_files_fail_without_poisoning_recovery() {
    let fixture = TestPackage::new();
    assert!(Package::read(&fixture.0).is_ok());
    fs::rename(
        fixture.0.join(PLUGIN_MANIFEST_FILE),
        fixture.0.join("manifest.json"),
    )
    .unwrap();
    assert_eq!(Package::read(&fixture.0).unwrap_err(), "package_unreadable");
    fs::rename(
        fixture.0.join("manifest.json"),
        fixture.0.join(PLUGIN_MANIFEST_FILE),
    )
    .unwrap();
    for name in ["plugin.json", "plugin.js"] {
        fs::write(fixture.0.join(name), [0xff]).unwrap();
        assert_eq!(Package::read(&fixture.0).unwrap_err(), "package_encoding");
        fixture.restore();
        assert!(Package::read(&fixture.0).is_ok());
    }
    fs::write(fixture.0.join("plugin.json"), "{invalid").unwrap();
    assert_eq!(Package::read(&fixture.0).unwrap_err(), "invalid_manifest");
    fixture.restore();
    for name in ["plugin.json", "plugin.js"] {
        let path = fixture.0.join(name);
        fs::remove_file(&path).unwrap();
        assert_eq!(Package::read(&fixture.0).unwrap_err(), "package_unreadable");
        fs::create_dir(&path).unwrap();
        assert_eq!(
            Package::read(&fixture.0).unwrap_err(),
            "package_file_rejected"
        );
        fs::remove_dir(&path).unwrap();
        fixture.restore();
        assert!(Package::read(&fixture.0).is_ok());
    }
    assert_eq!(
        Package::read(&fixture.0.join("plugin.json")).unwrap_err(),
        "package_directory_rejected"
    );
    assert!(Package::read(&fixture.0).is_ok());
}

#[cfg(unix)]
#[test]
fn symbolic_package_and_entry_paths_are_rejected_then_originals_load_again() {
    use std::os::unix::fs::symlink;
    let fixture = TestPackage::new();
    let original = Package::read(&fixture.0).unwrap();
    let original_manifest = serde_json::to_string(original.manifest()).unwrap();
    assert_eq!(
        Package::read(std::path::Path::new("")).err(),
        Some("package_unreadable")
    );
    assert_eq!(
        Package::read(&fixture.0.join("missing/../")).err(),
        Some("package_unreadable"),
        "a nonexistent path component must retain its filesystem meaning"
    );
    let linked = fixture.0.join("linked-package");
    symlink(&fixture.0, &linked).unwrap();
    for suffix in ["", "/", "/.", "//.//", "/./."] {
        // Preserve each caller spelling, including its trailing separators.
        let mut linked_path = linked.as_os_str().to_owned();
        linked_path.push(suffix);
        assert_eq!(
            Package::read(PathBuf::from(linked_path).as_path()).err(),
            Some("package_directory_rejected"),
            "symbolic package directory with suffix {suffix:?} was admitted"
        );
        let mut original_path = fixture.0.as_os_str().to_owned();
        original_path.push(suffix);
        let same_package = Package::read(PathBuf::from(original_path).as_path()).unwrap();
        assert_eq!(same_package.source(), SOURCE);
        assert_eq!(
            serde_json::to_string(same_package.manifest()).unwrap(),
            original_manifest
        );
    }
    for name in ["plugin.json", "plugin.js"] {
        let original_path = fixture.0.join(name);
        let target = fixture.0.join(format!("{name}.original"));
        fs::rename(&original_path, &target).unwrap();
        symlink(&target, &original_path).unwrap();
        assert_eq!(
            Package::read(&fixture.0).unwrap_err(),
            "package_file_rejected"
        );
        fs::remove_file(&original_path).unwrap();
        fs::rename(target, original_path).unwrap();
        let recovered = Package::read(&fixture.0).unwrap();
        assert_eq!(recovered.source(), SOURCE);
        assert_eq!(
            serde_json::to_string(recovered.manifest()).unwrap(),
            original_manifest
        );
        assert_eq!(original.source(), SOURCE);
        assert_eq!(
            serde_json::to_string(original.manifest()).unwrap(),
            original_manifest
        );
    }
}

#[cfg(unix)]
#[test]
fn replaced_entry_objects_are_rejected_at_open_then_packages_load_again() {
    use std::{
        fs::OpenOptions,
        os::unix::fs::{OpenOptionsExt, symlink},
        process::Command,
        sync::mpsc,
        thread,
    };

    let fixture = TestPackage::new();
    let original = Package::read(&fixture.0).unwrap();
    let directory = super::files::Directory::open(&fixture.0).unwrap();
    let path = fixture.0.join("plugin.js");
    let saved = fixture.0.join("original.js");

    // Split the real path observation and final open at their boundary. This
    // makes each replacement deterministic without a production test hook or
    // relying on a racing writer to win a scheduling window inside load.
    assert!(fs::symlink_metadata(&path).unwrap().is_file());
    fs::rename(&path, &saved).unwrap();
    symlink(&saved, &path).unwrap();
    let linked_open = directory.open_regular("plugin.js", MAX_SOURCE_BYTES).err();
    let linked_load = Package::read(&fixture.0).err();
    fs::remove_file(&path).unwrap();
    fs::rename(&saved, &path).unwrap();
    let after_link = Package::read(&fixture.0).unwrap();

    assert!(fs::symlink_metadata(&path).unwrap().is_file());
    fs::remove_file(&path).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let opening_directory = super::files::Directory::open(&fixture.0).unwrap();
    let (finished, completed) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        let result = opening_directory.open_regular("plugin.js", MAX_SOURCE_BYTES);
        let _ = finished.send(());
        result
    });
    let completion = completed.recv_timeout(Duration::from_secs(1));
    // Reclaim a guard-disabled comparison too: wake its blocking open before
    // join, without reading any FIFO bytes or abandoning a test-owned thread.
    let rescue = matches!(completion, Err(mpsc::RecvTimeoutError::Timeout)).then(|| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open(&path)
            .expect("test FIFO rescue must not wait for a peer")
    });
    let fifo_open = reader.join().expect("package file opener panicked").err();
    drop(rescue);
    let fifo_load = Package::read(&fixture.0).err();
    fs::remove_file(&path).unwrap();
    fixture.restore();
    let after_fifo = Package::read(&fixture.0).unwrap();

    assert!(fs::symlink_metadata(&path).unwrap().is_file());
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let directory_open = directory.open_regular("plugin.js", MAX_SOURCE_BYTES).err();
    fs::remove_dir(&path).unwrap();
    fs::write(&path, vec![b' '; MAX_SOURCE_BYTES + 1]).unwrap();
    let oversized_open = directory.open_regular("plugin.js", MAX_SOURCE_BYTES).err();
    let oversized_load = Package::read(&fixture.0).err();
    fixture.restore();
    let after_size = Package::read(&fixture.0).unwrap();

    fs::write(&path, [0xff]).unwrap();
    let invalid_encoding = Package::read(&fixture.0).err();
    fixture.restore();
    let recovered = Package::read(&fixture.0).unwrap();
    drop(directory);
    drop(fixture);

    // Every path is restored and every descriptor/thread released before the
    // new guard assertions, including when a comparison follows the link or
    // waits for the FIFO rescue. The retained Package never rereads disk.
    for package in [original, after_link, after_fifo, after_size, recovered] {
        assert_eq!(package.source(), SOURCE);
        assert_eq!(package.manifest().name, "dev.test.package");
    }
    assert_eq!(
        (linked_open, completion, fifo_open),
        (
            Some("package_file_rejected"),
            Ok(()),
            Some("package_file_rejected"),
        ),
        "final open must reject a replaced link and FIFO without waiting for a writer"
    );
    assert_eq!(linked_load, Some("package_file_rejected"));
    assert_eq!(fifo_load, Some("package_file_rejected"));
    assert_eq!(directory_open, Some("package_file_rejected"));
    assert_eq!(oversized_open, Some("package_file_rejected"));
    assert_eq!(oversized_load, Some("package_file_rejected"));
    assert_eq!(invalid_encoding, Some("package_encoding"));
}

#[test]
fn exact_file_budgets_allow_reviewed_bytes_and_reject_oversize_before_admission() {
    let manifest = format!(
        "{MANIFEST}{}",
        " ".repeat(MAX_MANIFEST_BYTES - MANIFEST.len())
    );
    let source = " ".repeat(MAX_SOURCE_BYTES);
    let fixture = TestPackage::new();
    fs::write(fixture.0.join("plugin.json"), &manifest).unwrap();
    fs::write(fixture.0.join("plugin.js"), &source).unwrap();
    let exact = Package::read(&fixture.0).unwrap();
    assert_eq!(exact.source().len(), MAX_SOURCE_BYTES);
    assert_eq!(exact.manifest().name, "dev.test.package");
    fs::write(fixture.0.join("plugin.json"), format!("{manifest} ")).unwrap();
    assert_eq!(
        Package::read(&fixture.0).unwrap_err(),
        "package_file_rejected"
    );
    fs::write(fixture.0.join("plugin.json"), &manifest).unwrap();
    fs::write(fixture.0.join("plugin.js"), format!("{source} ")).unwrap();
    assert_eq!(
        Package::read(&fixture.0).unwrap_err(),
        "package_file_rejected"
    );
    assert_eq!(
        package_sha256(&format!("{manifest} "), &source),
        Err("package_file_rejected")
    );
    assert_eq!(
        package_sha256(&manifest, &format!("{source} ")),
        Err("package_file_rejected")
    );
    fs::write(fixture.0.join("plugin.js"), &source).unwrap();
    assert_eq!(Package::read(&fixture.0).unwrap().source(), exact.source());
}

#[cfg(unix)]
#[test]
fn a_load_keeps_its_directory_after_ancestor_and_final_path_replacement() {
    use std::os::unix::fs::symlink;

    let root = TestPackage::new();
    let parent = root.0.join("parent");
    let package = parent.join("package");
    fs::create_dir(&parent).unwrap();
    fs::create_dir(&package).unwrap();
    fs::write(package.join("plugin.json"), MANIFEST).unwrap();
    fs::write(package.join("plugin.js"), SOURCE).unwrap();
    let directory = super::files::Directory::open(&package).unwrap();
    let manifest = directory.read("plugin.json", MAX_MANIFEST_BYTES).unwrap();

    // Rename a real ancestor between manifest and source reads, then install a
    // different valid package at the same spelling. No racing thread or hook.
    let retained = root.0.join("retained");
    fs::rename(&parent, &retained).unwrap();
    fs::create_dir(&parent).unwrap();
    fs::create_dir(&package).unwrap();
    let changed = "globalThis.handle = () => null;";
    fs::write(package.join("plugin.json"), MANIFEST).unwrap();
    fs::write(package.join("plugin.js"), changed).unwrap();
    assert_eq!(
        directory.read("plugin.js", MAX_SOURCE_BYTES).unwrap(),
        SOURCE
    );
    let expected = package_sha256(MANIFEST, SOURCE).unwrap();
    let replacement = Package::read(&package).unwrap();
    assert_eq!(
        replacement.require_sha256(&expected),
        Err("package_reference_mismatch")
    );
    assert_eq!(replacement.source(), changed);

    // Replacing the final directory with a symlink must neither redirect an
    // already owned directory nor permit a fresh load through that link.
    let original = retained.join("package");
    let saved = retained.join("saved");
    fs::rename(&original, &saved).unwrap();
    symlink(&package, &original).unwrap();
    let source = directory.read("plugin.js", MAX_SOURCE_BYTES).unwrap();
    let admitted = Package::from_parts(&manifest, source).unwrap();
    assert_eq!(admitted.source(), SOURCE);
    assert_eq!(
        Package::read(&original).err(),
        Some("package_directory_rejected")
    );
    for name in [
        "../plugin.js",
        "/plugin.js",
        "sub/plugin.js",
        "",
        "plugin.js/",
    ] {
        assert_eq!(
            directory.read(name, MAX_SOURCE_BYTES),
            Err("package_file_rejected")
        );
    }

    // Anchoring the directory does not freeze its entries. Changed bytes still
    // require independent admission, and links within it remain forbidden.
    fs::write(saved.join("plugin.js"), changed).unwrap();
    let changed_source = directory.read("plugin.js", MAX_SOURCE_BYTES).unwrap();
    assert_eq!(
        Package::from_parts(&manifest, changed_source)
            .unwrap()
            .require_sha256(&expected),
        Err("package_reference_mismatch")
    );
    fs::remove_file(saved.join("plugin.js")).unwrap();
    symlink(package.join("plugin.js"), saved.join("plugin.js")).unwrap();
    assert_eq!(
        directory.read("plugin.js", MAX_SOURCE_BYTES),
        Err("package_file_rejected")
    );
    fs::remove_file(saved.join("plugin.js")).unwrap();
    fs::write(saved.join("plugin.js"), SOURCE).unwrap();
    drop(directory);
    assert_eq!(Package::read(&saved).unwrap().source(), SOURCE);
    assert_eq!(admitted.source(), SOURCE);
}

#[test]
fn sha256_check_requires_the_exact_fingerprint() {
    // Independently generated with Python hashlib using the documented byte layout.
    let fingerprint = "3321421cc5e9e5343052b82587d2ab6d172802c1e0890bdc9d588e9446ad30ba";
    assert_eq!(package_sha256(MANIFEST, SOURCE).unwrap(), fingerprint);
    let package = Package::from_parts(MANIFEST, SOURCE.into()).unwrap();
    package.require_sha256(fingerprint).unwrap();
    for wrong in [
        "0".repeat(64),
        fingerprint.to_uppercase(),
        fingerprint[..63].into(),
        format!("{fingerprint}0"),
        "g".repeat(64),
    ] {
        assert_eq!(
            package.require_sha256(&wrong),
            Err("package_reference_mismatch")
        );
    }
}

pub(crate) fn packs(manifest: &mut serde_json::Value, data: &[u8], bytes: usize) -> Vec<u8> {
    use ring::digest::{SHA256, digest};
    let mut index = Vec::new();
    for chunk in data.chunks(ekdys_core::RESOURCE_BLOCK_BYTES) {
        index.extend_from_slice(digest(&SHA256, chunk).as_ref());
    }
    let mut start = 0;
    while index.len() - start > 4096 {
        let mut next = Vec::new();
        for page in index[start..].chunks(4096) {
            next.extend_from_slice(digest(&SHA256, page).as_ref());
        }
        start = index.len();
        index.extend(next);
    }
    manifest["resourcePacks"] = serde_json::json!({
        "bytes": bytes, "indexSha256": ekdys_core::encoding::encode_hex(digest(&SHA256, &index[start..]).as_ref()),
    });
    index
}

#[test]
fn logo_selects_only_the_named_bounded_package_resource() {
    use ring::digest::{SHA256, digest};
    let mut manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
    for (name, size, visible) in [
        ("logo.png", 4, true),
        ("other.png", 4, false),
        ("logo.png", MAX_LOGO_BYTES + 1, false),
    ] {
        let logo = vec![3; size];
        let entry = |name, bytes: &[u8]| serde_json::json!({"name":name, "bytes":bytes.len(), "sha256":ekdys_core::encoding::encode_hex(digest(&SHA256, bytes).as_ref())});
        manifest["resources"] = serde_json::json!([entry("first.bin", b"ab"), entry(name, &logo)]);
        let data = [b"ab".as_slice(), &logo].concat();
        let _index = packs(&mut manifest, &data, ekdys_core::RESOURCE_BLOCK_BYTES);
        let packaged = Package::read_with_resources(
            manifest.to_string(),
            |_| Ok(SOURCE.into()),
            |writer| {
                writer.receive("resources-0.bin", data.len(), |chunk| {
                    chunk.copy_from_slice(&data);
                    Ok(())
                })
            },
            &|| Ok(()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use ekdys_core::encoding::encode_hex;
            use std::os::unix::fs::PermissionsExt;
            let fixture = TestPackage::new();
            fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(fixture.0.join(PLUGIN_MANIFEST_FILE), manifest.to_string()).unwrap();
            let resources = fixture.0.join("resources-0.bin");
            fs::write(&resources, &data).unwrap();
            let expected = encode_hex(packaged.sha256());
            assert_eq!(
                Package::read_installed_logo(&fixture.0, &expected).unwrap(),
                visible.then(|| logo.clone())
            );
            assert_eq!(
                Package::read_installed_logo(&fixture.0, &"0".repeat(64)),
                Err("package_reference_mismatch")
            );
            if visible {
                fs::write(fixture.0.join(crate::RESOURCE_INDEX), &_index).unwrap();
                let installed = Package::read_installed(&fixture.0, &expected).unwrap();
                let mut damaged = data.clone();
                damaged[2] ^= 1;
                fs::write(resources, damaged).unwrap();
                assert_eq!(installed.logo(), Err("package_resource_mismatch"));
                assert_eq!(
                    Package::read_installed_logo(&fixture.0, &expected),
                    Err("package_resource_mismatch")
                );
            }
        }
        assert_eq!(declares_logo(packaged.manifest()), visible);
        assert_eq!(
            packaged.logo().unwrap().as_deref(),
            visible.then_some(logo.as_slice())
        );
    }
}

#[cfg(any(unix, windows))]
#[test]
fn deployment_metadata_and_logo_do_not_admit_or_stage_unrelated_packs() {
    use ekdys_core::{RESOURCE_BLOCK_BYTES as BLOCK, encoding::encode_hex};
    use ring::digest::{SHA256, digest};

    let fixture = TestPackage::new();
    let mut manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
    let mut data = vec![1; 2 * BLOCK - 1];
    let logo = b"logo";
    let hash = |bytes: &[u8]| encode_hex(digest(&SHA256, bytes).as_ref());
    manifest["resources"] = serde_json::json!([
        {"name":"first.bin", "bytes":data.len(), "sha256":hash(&data)},
        {"name":"logo.png", "bytes":logo.len(), "sha256":hash(logo)}
    ]);
    data.extend_from_slice(logo);
    packs(&mut manifest, &data, BLOCK);
    let text = manifest.to_string();
    let path = &fixture.0;
    fs::write(path.join(PLUGIN_MANIFEST_FILE), &text).unwrap();
    let (manifest, bytes, sha256) = Package::read_metadata(path).unwrap();
    let expected = package_sha256(&text, SOURCE).unwrap();
    assert!(declares_logo(&manifest));
    assert_eq!(encode_hex(&sha256), expected);
    assert_eq!(bytes, text.len() + SOURCE.len() + data.len());

    // The icon straddles two packs. The first pack and index are absent.
    fs::write(path.join("resources-1.bin"), &data[BLOCK..2 * BLOCK]).unwrap();
    let last = path.join("resources-2.bin");
    fs::write(&last, &data[2 * BLOCK..]).unwrap();
    assert_eq!(
        Package::read_logo(path, &expected).unwrap().as_deref(),
        Some(logo.as_slice())
    );
    assert_eq!(Package::read(path).unwrap_err(), "package_unreadable");
    fs::write(&last, b"bad").unwrap();
    assert_eq!(
        Package::read_logo(path, &expected),
        Err("package_resource_mismatch")
    );
    fs::write(path.join("plugin.js"), format!("{SOURCE}\n")).unwrap();
    assert_eq!(
        Package::read_logo(path, &expected),
        Err("package_reference_mismatch")
    );
}

#[cfg(unix)]
#[test]
fn installed_resources_authenticate_the_index_then_only_the_requested_blocks() {
    use ekdys_core::ResourceReader;
    use ekdys_core::encoding::encode_hex;
    use ring::digest::{SHA256, digest};
    use std::os::unix::fs::PermissionsExt;

    let fixture = TestPackage::new();
    fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o700)).unwrap();
    let parts = [vec![1; 32771], vec![2; 32767]];
    let mut manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
    manifest["resources"] = serde_json::json!(
        parts
            .iter()
            .enumerate()
            .map(|(index, bytes)| {
                serde_json::json!({"name": format!("sample-{index}.png"), "bytes": bytes.len(),
            "sha256": encode_hex(digest(&SHA256, bytes).as_ref())})
            })
            .collect::<Vec<_>>()
    );
    let bytes = parts.concat();
    let size = ekdys_core::RESOURCE_BLOCK_BYTES;
    let mut index = packs(&mut manifest, &bytes, size);
    let manifest = manifest.to_string();
    let expected = package_sha256(&manifest, SOURCE).unwrap();
    fs::write(fixture.0.join(PLUGIN_MANIFEST_FILE), &manifest).unwrap();
    let first = fixture.0.join("resources-0.bin");
    let second = fixture.0.join("resources-1.bin");
    let index_path = fixture.0.join(crate::RESOURCE_INDEX);
    let stale = "0".repeat(64);
    assert_eq!(
        Package::read_installed_metadata(&fixture.0, &stale).unwrap_err(),
        "package_reference_mismatch"
    );
    assert_eq!(
        Package::read_installed(&fixture.0, &stale).unwrap_err(),
        "package_reference_mismatch"
    );
    assert_eq!(
        Package::read_for_update(&fixture.0, Some(&stale), &|| Ok(())).err(),
        Some("package_reference_mismatch")
    );

    fs::write(&index_path, &index).unwrap();
    let (selected, package_bytes) =
        Package::read_installed_metadata(&fixture.0, &expected).unwrap();
    assert_eq!(selected.resources.len(), 2);
    let package = Package::read_installed(&fixture.0, &expected).unwrap();
    assert_eq!(package_bytes, package.byte_len());
    let resources = &package.resources;
    // Neither pack existed at open. The untouched second one is still unnecessary.
    fs::write(&first, &bytes[..size]).unwrap();
    let mut range = [0; 4];
    resources.read_exact_at(size - 4, &mut range).unwrap();
    assert_eq!(range, [2; 4]);
    assert!(resources.read_exact_at(size - 2, &mut range).is_err());
    fs::write(&second, &bytes[size..]).unwrap();
    resources.read_exact_at(size - 2, &mut range).unwrap();
    assert_eq!(range, [2; 4]);
    fs::write(&second, [9, 2]).unwrap();
    assert_eq!(
        resources.read_exact_at(size - 2, &mut range),
        Err("package_resource_mismatch")
    );
    assert_eq!(
        Package::read(&fixture.0).unwrap_err(),
        "package_resource_mismatch"
    );
    fs::write(&second, [2]).unwrap();
    assert_eq!(
        resources.read_exact_at(size, &mut range[..1]),
        Err("package_resources_missing")
    );
    fs::write(&second, [2, 2, 3]).unwrap();
    assert_eq!(
        resources.read_exact_at(size, &mut range[..1]),
        Err("package_file_rejected")
    );
    fs::write(&second, [2, 2]).unwrap();
    index[0] ^= 1;
    fs::write(&index_path, &index).unwrap();
    assert_eq!(
        Package::read_installed(&fixture.0, &expected).unwrap_err(),
        "package_resource_mismatch"
    );
    // A changed index is not substituted into a running package.
    resources.read_exact_at(size - 2, &mut range).unwrap();
}
