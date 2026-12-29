#![cfg(all(feature = "sqlcipher", unix))]

//! Private subprocess fixture driven by check_product_storage.py. Only the
//! synthetic wrapping root enters stdin; a SQLCipher DEK is never exported.

use ekdys_core::{Capability, Consent, Host, Manifest, Permission};
use ekdys_storage::{Context, DataKey, Limits, SEALED_KEY_BYTES, SealedKey, Store};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::Duration,
};
use zeroize::Zeroizing;

const PLUGIN: &str = "dev.ekdys.key-handoff";
const RECORD: &str = "draft:handoff";
const ORIGINAL: &[u8] = b"EKDYS_SEALED_KEY_PROCESS_ORIGINAL";
const UPDATED: &[u8] = b"EKDYS_SEALED_KEY_PROCESS_UPDATED";

fn context() -> Context {
    Context::new(
        [0x67; 16],
        PLUGIN,
        "subject:handoff",
        Limits::new(4, 262_144).unwrap(),
    )
    .unwrap()
}

fn host() -> Host {
    let mut host = Host::new().unwrap();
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
                purpose: "Recover synthetic private records from protected key material".into(),
                required: false,
            })
            .collect(),
    })
    .unwrap();
    host.enable(PLUGIN).unwrap();
    host
}

fn approve(host: &mut Host) {
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        host.decide(PLUGIN, capability, Consent::Allow, Duration::from_secs(30))
            .unwrap();
    }
}

fn plaintext(store: &mut Store, host: &Host, revision: u64, value: &[u8]) {
    let record = store
        .begin_read(host, RECORD)
        .unwrap()
        .finish(host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, revision);
    assert!(record.value.as_slice() == value, "handoff_record_mismatch");
}

#[test]
#[ignore = "private anonymous-pipe subprocess fixture, invoked by check_product_storage.py"]
fn protected_key_handoff_child() {
    let mode = std::env::var("EKDYS_KEY_HANDOFF_MODE").expect("explicit fixture mode");
    let directory = std::env::var_os("EKDYS_KEY_HANDOFF_DIRECTORY").expect("explicit fixture path");
    let directory = Path::new(&directory);
    let mut input = Zeroizing::new([0; 72]);
    std::io::stdin()
        .read_exact(input.as_mut())
        .expect("bounded pipe handoff");
    assert_eq!(std::io::stdin().read(&mut [0; 1]).unwrap(), 0);
    let mut root = Zeroizing::new([0; 32]);
    root.copy_from_slice(&input[..32]);
    let expected_hash: [u8; 32] = input[32..64].try_into().unwrap();
    let epoch = u64::from_be_bytes(input[64..].try_into().unwrap());
    drop(input);
    let material = directory.join("material/key.sealed");
    let database = directory.join("database/records.db");
    let context = context();

    if mode == "prepare" {
        let sealed = SealedKey::generate(root, &context, epoch).unwrap();
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&material)
            .expect("create only fixture-owned ciphertext");
        file.write_all(sealed.as_bytes()).unwrap();
        file.sync_all().unwrap();
        File::open(material.parent().unwrap())
            .unwrap()
            .sync_all()
            .unwrap();
        let hash = sealed.hash();
        let hexadecimal = hash
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        println!("storage_key_material_hash={hexadecimal}");
        return;
    }

    let mut ciphertext = Vec::with_capacity(SEALED_KEY_BYTES + 1);
    File::open(&material)
        .unwrap()
        .take((SEALED_KEY_BYTES + 1) as u64)
        .read_to_end(&mut ciphertext)
        .unwrap();
    assert_eq!(ciphertext.len(), SEALED_KEY_BYTES);
    let key = || -> Result<DataKey, &'static str> {
        SealedKey::open(
            &ciphertext,
            &expected_hash,
            Zeroizing::new(*root),
            &context,
            epoch,
        )
    };
    if mode.starts_with("reject-") {
        let expected = match mode.as_str() {
            "reject-root" => "storage_key_integrity",
            "reject-hash" => "storage_key_mismatch",
            _ => panic!("invalid fixture refusal"),
        };
        assert_eq!(key().err(), Some(expected));
        println!("storage_key_handoff_refused");
        return;
    }

    let mut host = host();
    if mode == "create" {
        assert_eq!(
            Store::create(&database, key().unwrap(), context.clone(), &host).err(),
            Some("permission_denied")
        );
        assert!(!database.exists());
        approve(&mut host);
        let mut store = Store::create(&database, key().unwrap(), context.clone(), &host).unwrap();
        assert_eq!(
            store
                .begin_write(
                    &host,
                    RECORD,
                    None,
                    ORIGINAL,
                    ekdys_storage::Compression::Disabled
                )
                .unwrap()
                .commit(&host),
            Ok(1)
        );
        plaintext(&mut store, &host, 1, ORIGINAL);
        store.close().unwrap();
        drop(store);
        println!("storage_key_handoff_created");
        return;
    }

    assert!(matches!(mode.as_str(), "restore" | "confirm"));
    let mut store = Store::open(&database, key().unwrap(), context.clone(), &host).unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    approve(&mut host);
    if mode == "restore" {
        plaintext(&mut store, &host, 1, ORIGINAL);
        assert_eq!(
            store
                .begin_write(
                    &host,
                    RECORD,
                    Some(1),
                    UPDATED,
                    ekdys_storage::Compression::Disabled
                )
                .unwrap()
                .commit(&host),
            Ok(2)
        );
        host.lock_authorization();
        store.lock().unwrap();
        assert_eq!(
            store.unlock(key().unwrap(), &host),
            Err("authorization_locked")
        );
        host.unlock_authorization().unwrap();
        store.unlock(key().unwrap(), &host).unwrap();
        assert_eq!(
            store.begin_read(&host, RECORD).err(),
            Some("plugin_disabled")
        );
        host.enable(PLUGIN).unwrap();
        assert_eq!(
            store.begin_read(&host, RECORD).err(),
            Some("permission_denied")
        );
        approve(&mut host);
    }
    plaintext(&mut store, &host, 2, UPDATED);
    store.close().unwrap();
    drop(store);
    assert_eq!(std::fs::metadata(&material).unwrap().mode() & 0o777, 0o600);
    println!("storage_key_handoff_restored");
}
