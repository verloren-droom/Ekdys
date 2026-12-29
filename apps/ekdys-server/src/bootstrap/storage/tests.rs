use super::*;
use crate::encoding::encode_hex;
use serde_json::{Value, json};
use std::{
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink},
    sync::atomic::{AtomicU64, Ordering},
};

fn reference_context() -> Context {
    Context::new(
        [0x3a; 16],
        PLUGIN,
        "messages",
        Limits::new(32, 131_072).unwrap(),
    )
    .unwrap()
}

fn reference_plan(database: &str) -> StorageReferencePlan {
    StorageReferencePlan::new(Path::new(database), reference_context(), EPOCH).unwrap()
}

fn file_identity(path: &Path) -> (u64, u64, i64, i64, Vec<u8>) {
    let metadata = fs::metadata(path).unwrap();
    (
        metadata.dev(),
        metadata.ino(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        fs::read(path).unwrap(),
    )
}

fn record_host() -> ekdys_core::Host {
    use ekdys_core::{Capability, Manifest, Permission};
    let mut host = ekdys_core::Host::new().unwrap();
    host.install(Manifest {
        format_version: 1,
        description: None,
        repository: None,
        name: PLUGIN.into(),
        version: "0.1.1".into(),
        author: None,
        api_version: 1,
        target: "server".into(),
        main: ekdys_core::PluginEntry::JavaScript,
        dependencies: Vec::new(),
        contributions: Vec::new(),
        resources: Vec::new(),
        resource_packs: None,
        permissions: [Capability::StorageRead, Capability::StorageWrite]
            .into_iter()
            .map(|capability| Permission {
                capability,
                scope: "self".into(),
                purpose: "Use synthetic encrypted records after retaining their key reference"
                    .into(),
                required: false,
            })
            .collect(),
    })
    .unwrap();
    host.enable(PLUGIN).unwrap();
    host
}

fn allow_record(host: &mut ekdys_core::Host, capability: ekdys_core::Capability) {
    host.decide(
        PLUGIN,
        capability,
        ekdys_core::Consent::Allow,
        std::time::Duration::from_secs(60),
    )
    .unwrap();
}

const PLUGIN: &str = "dev.ekdys.records";
const ROOT: [u8; 32] = [43; 32];
const EPOCH: u64 = 7;

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-storage-reference-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    for name in ["reference", "data", "other"] {
                        DirBuilder::new()
                            .mode(0o700)
                            .create(path.join(name))
                            .unwrap();
                    }
                    return Self(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("storage reference directory creation failed: {error}"),
            }
        }
    }

    fn reference(&self) -> PathBuf {
        self.0.join("reference/storage.json")
    }

    fn database(&self) -> PathBuf {
        self.0.join("data/records.db")
    }

    fn document(&self) -> Value {
        let context = Context::new(
            [0x3a; 16],
            PLUGIN,
            "messages",
            Limits::new(32, 131_072).unwrap(),
        )
        .unwrap();
        let sealed = SealedKey::generate(Zeroizing::new(ROOT), &context, EPOCH).unwrap();
        json!({
            "database": "../data/records.db",
            "storeId": encode_hex(context.store_id()),
            "namespace": context.namespace(),
            "maxRecords": context.limits().max_records(),
            "maxBytes": context.limits().max_bytes(),
            "epoch": EPOCH,
            "sealedKey": encode_hex(sealed.as_bytes()),
        })
    }

    fn write(&self, raw: &str) -> String {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(self.reference())
            .unwrap();
        file.write_all(raw.as_bytes()).unwrap();
        file.set_permissions(Permissions::from_mode(0o600)).unwrap();
        encode_hex(&hash(raw.as_bytes()))
    }

    fn load(&self, expected: &str) -> Result<StorageReference, &'static str> {
        StorageReference::load(&self.reference(), expected, PLUGIN)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            result.expect("storage reference directory cleanup failed");
        }
    }
}

#[test]
fn pinned_reference_keeps_one_owner_and_binds_fresh_keys_to_the_admitted_application() {
    let directory = Directory::new();
    let raw = directory.document().to_string();
    let expected = directory.write(&raw);
    let reference = directory.load(&expected).unwrap();
    assert_eq!(
        reference.database_path(),
        directory.0.canonicalize().unwrap().join("data/records.db")
    );
    assert_eq!(reference.context().plugin(), PLUGIN);
    assert_eq!(reference.context().namespace(), "messages");
    assert!(!directory.database().exists());
    assert_eq!(
        directory.load(&expected).err(),
        Some("storage_reference_busy")
    );
    assert_eq!(
        StorageReference::load(
            &directory.0.join("reference/./storage.json"),
            &expected,
            PLUGIN,
        )
        .err(),
        Some("storage_reference_busy")
    );
    assert_eq!(
        reference.unseal(Zeroizing::new([44; 32])).err(),
        Some("storage_key_integrity")
    );
    assert!(reference.unseal(Zeroizing::new(ROOT)).is_ok());
    assert_eq!(fs::read_to_string(directory.reference()).unwrap(), raw);
    assert!(!directory.database().exists());
    for other in [directory.reference(), directory.database()] {
        assert_eq!(
            reference.require_separate_from(&other),
            Err("storage_reference_invalid_target")
        );
    }
    reference
        .require_separate_from(&directory.0.join("other/credentials.json"))
        .unwrap();
    // The reference never acquires the database owner's lease.
    let database_owner = File::open(directory.0.join("data")).unwrap();
    database_owner.try_lock().unwrap();
    drop(database_owner);
    // An old directory observation cannot authorize a replacement parent.
    fs::rename(directory.0.join("data"), directory.0.join("saved-data")).unwrap();
    DirBuilder::new()
        .mode(0o700)
        .create(directory.0.join("data"))
        .unwrap();
    assert_eq!(
        reference.unseal(Zeroizing::new(ROOT)).err(),
        Some("storage_reference_invalid_target")
    );
    fs::remove_dir(directory.0.join("data")).unwrap();
    fs::rename(directory.0.join("saved-data"), directory.0.join("data")).unwrap();
    assert!(reference.unseal(Zeroizing::new(ROOT)).is_ok());
    drop(reference);

    let wrong_application =
        StorageReference::load(&directory.reference(), &expected, "dev.ekdys.other").unwrap();
    assert_eq!(
        wrong_application.unseal(Zeroizing::new(ROOT)).err(),
        Some("storage_key_integrity")
    );
    drop(wrong_application);
    let mut absolute = directory.document();
    absolute["database"] = json!(directory.database());
    let expected = directory.write(&absolute.to_string());
    let reloaded = directory.load(&expected).unwrap();
    assert!(reloaded.database_path().is_absolute());
    assert!(reloaded.unseal(Zeroizing::new(ROOT)).is_ok());
}

#[test]
fn replacement_and_schema_errors_never_discover_a_new_pin_or_initialize_a_database() {
    let directory = Directory::new();
    let document = directory.document();
    let raw = document.to_string();
    let expected = directory.write(&raw);
    let reference = directory.load(&expected).unwrap();
    let replacement = directory.document().to_string();
    directory.write(&replacement);
    assert_eq!(
        reference.unseal(Zeroizing::new(ROOT)).err(),
        Some("storage_reference_mismatch")
    );
    directory.write(&raw);
    assert!(reference.unseal(Zeroizing::new(ROOT)).is_ok());
    drop(reference);

    let mut malformed = Vec::new();
    let mut missing = document.clone();
    missing.as_object_mut().unwrap().remove("epoch");
    malformed.push(missing.to_string());
    let mut unknown = document.clone();
    unknown["plugin"] = json!(PLUGIN);
    malformed.push(unknown.to_string());
    malformed.push(format!("{},\"epoch\":7}}", raw.strip_suffix('}').unwrap()));
    for (field, invalid) in [
        ("epoch", json!(0)),
        ("epoch", json!(1.5)),
        ("maxRecords", json!(4097)),
        ("maxBytes", json!(-1)),
        ("storeId", json!("00".repeat(16))),
        ("storeId", json!("3A".repeat(16))),
        (
            "sealedKey",
            json!(document["sealedKey"].as_str().unwrap().to_uppercase()),
        ),
        ("namespace", json!("")),
        ("database", Value::Null),
    ] {
        let mut invalid_document = document.clone();
        invalid_document[field] = invalid;
        malformed.push(invalid_document.to_string());
    }
    malformed.push(format!("{} ", " ".repeat(4096)));
    for invalid in malformed {
        let invalid_hash = directory.write(&invalid);
        if invalid.len() <= 4096 {
            assert_eq!(
                directory.load(&expected).err(),
                Some("storage_reference_mismatch")
            );
        }
        assert_eq!(
            directory.load(&invalid_hash).err(),
            Some("invalid_storage_reference")
        );
        assert!(!directory.database().exists());
    }
    directory.write(&raw);
    assert_eq!(
        directory.load(&"A".repeat(64)).err(),
        Some("invalid_storage_reference_hash")
    );
    assert!(
        directory
            .load(&expected)
            .unwrap()
            .unseal(Zeroizing::new(ROOT))
            .is_ok()
    );
}

#[test]
fn private_file_and_directory_rules_survive_permission_failures_and_recover_explicitly() {
    let directory = Directory::new();
    let document = directory.document();
    let raw = document.to_string();
    let expected = directory.write(&raw);
    let reference = directory.load(&expected).unwrap();
    fs::set_permissions(directory.reference(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        reference.unseal(Zeroizing::new(ROOT)).err(),
        Some("storage_reference_permissions")
    );
    fs::set_permissions(directory.reference(), Permissions::from_mode(0o600)).unwrap();
    assert!(reference.unseal(Zeroizing::new(ROOT)).is_ok());
    drop(reference);

    let linked = directory.0.join("other/linked.json");
    fs::hard_link(directory.reference(), &linked).unwrap();
    assert_eq!(
        directory.load(&expected).err(),
        Some("storage_reference_invalid_target")
    );
    fs::remove_file(&linked).unwrap();
    let moved = directory.0.join("other/saved.json");
    fs::rename(directory.reference(), &moved).unwrap();
    symlink(&moved, directory.reference()).unwrap();
    assert_eq!(
        directory.load(&expected).err(),
        Some("storage_reference_invalid_target")
    );
    fs::remove_file(directory.reference()).unwrap();
    fs::rename(&moved, directory.reference()).unwrap();

    fs::set_permissions(directory.0.join("data"), Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        directory.load(&expected).err(),
        Some("storage_reference_invalid_target")
    );
    fs::set_permissions(directory.0.join("data"), Permissions::from_mode(0o700)).unwrap();
    let alias = directory.0.join("data-alias");
    symlink(directory.0.join("data"), &alias).unwrap();
    for database in [
        "records.db".to_owned(),
        "../data-alias/records.db".to_owned(),
        "../data/".to_owned(),
        "\0".to_owned(),
        "x".repeat(MAX_PATH_BYTES + 1),
    ] {
        let mut invalid = document.clone();
        invalid["database"] = json!(database);
        let invalid_hash = directory.write(&invalid.to_string());
        assert_eq!(
            directory.load(&invalid_hash).err(),
            Some("storage_reference_invalid_target")
        );
    }
    directory.write(&raw);
    assert!(
        directory
            .load(&expected)
            .unwrap()
            .unseal(Zeroizing::new(ROOT))
            .is_ok()
    );
    assert!(!directory.database().exists());
}

#[test]
fn created_reference_is_confirmed_without_rewriting_and_survives_deployment_migration() {
    use ekdys_core::Capability;
    use ekdys_storage::Store;

    let mut directory = Directory::new();
    let plan = reference_plan("../data/records.db");
    let expected = plan
        .create(&directory.reference(), Zeroizing::new(ROOT))
        .unwrap();
    assert!(!directory.database().exists());
    let original = file_identity(&directory.reference());
    let raw = std::str::from_utf8(&original.4).unwrap();
    assert!(
        !raw.contains(&encode_hex(&ROOT)),
        "storage_reference_root_disclosed"
    );
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Ok(expected.clone())
    );
    assert_eq!(file_identity(&directory.reference()), original);
    assert_eq!(
        plan.create(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_reference_exists")
    );
    assert_eq!(file_identity(&directory.reference()), original);

    // A retained reference/key is not permission to create or read a database.
    let reference = directory.load(&expected).unwrap();
    let mut host = record_host();
    assert_eq!(
        Store::create(
            &directory.database(),
            reference.unseal(Zeroizing::new(ROOT)).unwrap(),
            reference.context().clone(),
            &host
        )
        .err(),
        Some("permission_denied")
    );
    assert!(!directory.database().exists());
    allow_record(&mut host, Capability::StorageWrite);
    let mut store = Store::create(
        &directory.database(),
        reference.unseal(Zeroizing::new(ROOT)).unwrap(),
        reference.context().clone(),
        &host,
    )
    .unwrap();
    store
        .begin_write(
            &host,
            "message:first",
            None,
            b"SYNTHETIC_RETAINED_REFERENCE_RECORD",
            ekdys_storage::Compression::Disabled,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    assert_eq!(
        store.begin_read(&host, "message:first").err(),
        Some("permission_denied")
    );
    drop(reference);
    // Confirmation only leases the reference; an active database owner does
    // not block it, and no database reopen or key/grant takeover takes place.
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Ok(expected.clone())
    );
    assert_eq!(file_identity(&directory.reference()), original);
    store.close().unwrap();
    drop(store);

    let migrated = directory.0.with_extension("migrated");
    fs::rename(&directory.0, &migrated).unwrap();
    directory.0 = migrated;
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Ok(expected.clone())
    );
    assert_eq!(file_identity(&directory.reference()), original);
    let reference = directory.load(&expected).unwrap();
    assert_eq!(
        reference.database_path(),
        directory.database().canonicalize().unwrap()
    );
    let mut fresh_host = record_host();
    let mut reopened = Store::open(
        &directory.database(),
        reference.unseal(Zeroizing::new(ROOT)).unwrap(),
        reference.context().clone(),
        &fresh_host,
    )
    .unwrap();
    assert_eq!(
        reopened.begin_read(&fresh_host, "message:first").err(),
        Some("permission_denied")
    );
    allow_record(&mut fresh_host, Capability::StorageRead);
    let record = reopened
        .begin_read(&fresh_host, "message:first")
        .unwrap()
        .finish(&fresh_host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 1);
    assert!(record.value.as_slice() == b"SYNTHETIC_RETAINED_REFERENCE_RECORD");
    assert_eq!(
        reopened
            .begin_write(
                &fresh_host,
                "message:first",
                Some(1),
                b"SYNTHETIC_MIGRATED_RECORD",
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("permission_denied")
    );
    allow_record(&mut fresh_host, Capability::StorageWrite);
    assert_eq!(
        reopened
            .begin_write(
                &fresh_host,
                "message:first",
                Some(1),
                b"SYNTHETIC_MIGRATED_RECORD",
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&fresh_host),
        Ok(2)
    );
    reopened.close().unwrap();
    drop(reopened);
    drop(reference);
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Ok(expected)
    );
    assert_eq!(file_identity(&directory.reference()), original);
}

#[test]
fn confirmation_requires_the_exact_plan_and_root_without_learning_a_runtime_pin() {
    let directory = Directory::new();
    let plan = reference_plan("../data/records.db");
    let expected = plan
        .create(&directory.reference(), Zeroizing::new(ROOT))
        .unwrap();
    let original = file_identity(&directory.reference());
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new([44; 32])),
        Err("storage_key_integrity")
    );
    assert_eq!(
        reference_plan("../data/./records.db")
            .confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_reference_mismatch")
    );
    let other_epoch = StorageReferencePlan::new(
        Path::new("../data/records.db"),
        reference_context(),
        EPOCH + 1,
    )
    .unwrap();
    assert_eq!(
        other_epoch.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_reference_mismatch")
    );
    let other_context = Context::new(
        [0x3b; 16],
        PLUGIN,
        "messages",
        Limits::new(32, 131_072).unwrap(),
    )
    .unwrap();
    let other_plan =
        StorageReferencePlan::new(Path::new("../data/records.db"), other_context, EPOCH).unwrap();
    assert_eq!(
        other_plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_reference_mismatch")
    );
    assert_eq!(file_identity(&directory.reference()), original);

    // A valid key envelope alone does not authenticate the JSON database path.
    let mut changed: Value = serde_json::from_slice(&original.4).unwrap();
    changed["database"] = json!("../other/records.db");
    let changed_hash = directory.write(&changed.to_string());
    assert!(
        directory
            .load(&changed_hash)
            .unwrap()
            .unseal(Zeroizing::new(ROOT))
            .is_ok()
    );
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_reference_mismatch")
    );
    assert_eq!(
        directory.load(&expected).err(),
        Some("storage_reference_mismatch")
    );

    let mut damaged: Value = serde_json::from_slice(&original.4).unwrap();
    let mut ciphertext = damaged["sealedKey"].as_str().unwrap().to_owned();
    let last = ciphertext.pop().unwrap();
    ciphertext.push(if last == '0' { '1' } else { '0' });
    damaged["sealedKey"] = json!(ciphertext);
    directory.write(&damaged.to_string());
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_key_integrity")
    );
    let raw = std::str::from_utf8(&original.4).unwrap();
    directory.write(&format!("{},\"epoch\":7}}", raw.strip_suffix('}').unwrap()));
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Err("invalid_storage_reference")
    );
    directory.write(raw);
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Ok(expected.clone())
    );
    let mut wrong_pin = expected.clone();
    wrong_pin.replace_range(..1, if &expected[..1] == "0" { "1" } else { "0" });
    assert_eq!(
        directory.load(&wrong_pin).err(),
        Some("storage_reference_mismatch")
    );
    assert!(
        directory
            .load(&expected)
            .unwrap()
            .unseal(Zeroizing::new(ROOT))
            .is_ok()
    );
    assert!(!directory.database().exists());
}

#[test]
fn generation_and_confirmation_keep_private_ownership_and_recover_from_explicit_refusals() {
    let directory = Directory::new();
    let plan = reference_plan("../data/records.db");
    let reference_owner = File::open(directory.0.join("reference")).unwrap();
    reference_owner.try_lock().unwrap();
    assert_eq!(
        plan.create(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_reference_busy")
    );
    drop(reference_owner);
    let database_owner = File::open(directory.0.join("data")).unwrap();
    database_owner.try_lock().unwrap();
    assert_eq!(
        plan.create(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_reference_busy")
    );
    drop(database_owner);
    assert!(!directory.reference().exists());
    assert!(!directory.database().exists());
    assert_eq!(
        plan.create(
            &directory.0.join("data/reference.json"),
            Zeroizing::new(ROOT)
        ),
        Err("storage_reference_invalid_target")
    );
    let alias = directory.0.join("data-alias");
    symlink(directory.0.join("data"), &alias).unwrap();
    assert_eq!(
        reference_plan("../data-alias/records.db")
            .create(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_reference_invalid_target")
    );
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(directory.database())
        .unwrap();
    drop(file);
    assert_eq!(
        plan.create(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_exists")
    );
    assert!(!directory.reference().exists());
    assert_eq!(fs::metadata(directory.database()).unwrap().len(), 0);
    fs::remove_file(directory.database()).unwrap();

    let expected = plan
        .create(&directory.reference(), Zeroizing::new(ROOT))
        .unwrap();
    let original = file_identity(&directory.reference());
    fs::set_permissions(directory.reference(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_reference_permissions")
    );
    fs::set_permissions(directory.reference(), Permissions::from_mode(0o600)).unwrap();
    let linked = directory.0.join("other/reference.json");
    fs::hard_link(directory.reference(), &linked).unwrap();
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Err("storage_reference_invalid_target")
    );
    fs::remove_file(linked).unwrap();
    let database_owner = File::open(directory.0.join("data")).unwrap();
    database_owner.try_lock().unwrap();
    assert_eq!(
        plan.confirm(&directory.reference(), Zeroizing::new(ROOT)),
        Ok(expected)
    );
    drop(database_owner);
    assert_eq!(file_identity(&directory.reference()), original);

    for invalid in [
        "",
        ".",
        "..",
        "records.db/",
        "records.db/.",
        "records.db/..",
        "\0",
    ] {
        assert_eq!(
            StorageReferencePlan::validate_destination(Path::new(invalid)),
            Err("storage_reference_invalid_target")
        );
        assert_eq!(
            StorageReferencePlan::new(Path::new(invalid), reference_context(), EPOCH).err(),
            Some("storage_reference_invalid_target")
        );
    }
    let expanded_json = format!("{}.db", "\u{1}".repeat(900));
    assert_eq!(
        StorageReferencePlan::new(Path::new(&expanded_json), reference_context(), EPOCH).err(),
        Some("invalid_storage_reference")
    );
    assert_eq!(
        StorageReferencePlan::new(Path::new("../data/records.db"), reference_context(), 0).err(),
        Some("storage_key_epoch_invalid")
    );
    assert_eq!(
        fs::read_dir(directory.0.join("reference")).unwrap().count(),
        1
    );
    assert!(!directory.database().exists());
}
