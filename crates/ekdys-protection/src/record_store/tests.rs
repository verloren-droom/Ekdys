use super::*;
mod cost;
use crate::ProtectedRecord;
use ekdys_core::{Consent, HostError, Manifest};
use std::time::Duration;

const PLUGIN: &str = "dev.ekdys.protection";
const RECORD: &str = "draft";
const TTL: Duration = Duration::from_secs(900);
const MANIFEST: &str = r#"{
    "formatVersion": 1, "id": "dev.ekdys.protection", "version": "0.1.1",
    "publisher": "dev.ekdys", "apiVersion": 1, "target": "server", "entry": "plugin.js",
    "permissions": [
        {"capability": "host.record.read", "scope": "self",
         "purpose": "Read synthetic in-memory records", "required": true},
        {"capability": "host.record.write", "scope": "self",
         "purpose": "Write synthetic in-memory records", "required": true}
    ]
}"#;

fn installed_host() -> Host {
    let mut host = Host::new().unwrap();
    host.install(Manifest::parse(MANIFEST).unwrap()).unwrap();
    host
}

fn authorize(host: &mut Host) {
    for capability in [Capability::RecordRead, Capability::RecordWrite] {
        host.decide(PLUGIN, capability, Consent::Allow, TTL)
            .unwrap();
    }
    host.enable(PLUGIN).unwrap();
}

fn setup() -> (Host, KeyOwner, RecordStore) {
    let mut host = installed_host();
    authorize(&mut host);
    let mut owner = KeyOwner::new().unwrap();
    let store = RecordStore::new(&host, &mut owner, PLUGIN, RECORD).unwrap();
    owner.unlock().unwrap();
    (host, owner, store)
}

fn rejected<T>(result: Result<T, ProtectionError>, expected: ProtectionError) {
    match result {
        Err(actual) => assert_eq!(actual, expected),
        Ok(_) => panic!("operation unexpectedly succeeded"),
    }
}

fn write(store: &mut RecordStore, host: &Host, owner: &mut KeyOwner, input: &[u8]) -> u64 {
    let pending = store
        .begin_write(host, owner, input, Compression::Disabled)
        .unwrap();
    store.commit_write(host, owner, pending).unwrap()
}

fn read(store: &RecordStore, host: &Host, owner: &KeyOwner, expected: &[u8]) {
    let pending = store.begin_read(host, owner).unwrap();
    let plaintext = store.finish_read(host, owner, pending).unwrap();
    assert_eq!(plaintext.as_slice(), expected);
}

fn current(store: &RecordStore) -> &ProtectedRecord {
    &store.current.as_ref().unwrap().protected
}

// Fault fixtures stay private to tests; records have no public clone API.
fn copy_record(record: &ProtectedRecord) -> ProtectedRecord {
    ProtectedRecord {
        nonce: record.nonce,
        ciphertext: record.ciphertext.clone(),
    }
}

#[test]
fn explicit_authorization_and_unlock_precede_bounded_operations_and_recovery() {
    let mut host = installed_host();
    let mut owner = KeyOwner::new().unwrap();
    assert!(!owner.bound);
    assert!(!owner.unlocked);
    for name in [
        "".to_owned(),
        "a".repeat(65),
        "draft/other".into(),
        "草稿".into(),
    ] {
        rejected(
            RecordStore::new(&host, &mut owner, PLUGIN, &name),
            ProtectionError::InvalidInput,
        );
        assert!(!owner.bound);
    }
    let missing_host = Host::new().unwrap();
    rejected(
        RecordStore::new(&missing_host, &mut owner, PLUGIN, RECORD),
        ProtectionError::Authorization(HostError::Missing),
    );
    assert!(!owner.bound);
    let mut store = RecordStore::new(&host, &mut owner, PLUGIN, RECORD).unwrap();
    assert!(owner.bound);
    rejected(
        RecordStore::new(&host, &mut owner, PLUGIN, "other"),
        ProtectionError::KeyOwnerBound,
    );
    rejected(
        store.begin_write(&host, &mut owner, b"not authorized", Compression::Disabled),
        ProtectionError::Locked,
    );
    rejected(store.begin_read(&host, &owner), ProtectionError::Locked);
    owner.unlock().unwrap();
    rejected(
        store.begin_write(
            &host,
            &mut owner,
            b"still not authorized",
            Compression::Disabled,
        ),
        ProtectionError::Authorization(HostError::Disabled),
    );
    rejected(
        store.begin_read(&host, &owner),
        ProtectionError::Authorization(HostError::Disabled),
    );
    assert_eq!(store.revision(), 0);
    assert!(store.current.is_none());
    authorize(&mut host);
    rejected(
        store.begin_read(&host, &owner),
        ProtectionError::RecordMissing,
    );
    let abandoned = store
        .begin_write(&host, &mut owner, b"not committed", Compression::Disabled)
        .unwrap();
    assert_eq!(store.revision(), 0);
    rejected(
        store.begin_read(&host, &owner),
        ProtectionError::RecordMissing,
    );
    drop(abandoned);
    assert!(store.current.is_none());

    assert_eq!(write(&mut store, &host, &mut owner, b"synthetic draft"), 1);
    let first = current(&store);
    assert_eq!(u64::from_be_bytes(first.nonce[4..].try_into().unwrap()), 1);
    assert_eq!(
        first.ciphertext.len(),
        b"synthetic draft".len() + crate::ENCODED_HEADER_BYTES + 16
    );
    assert_ne!(
        &first.ciphertext[..b"synthetic draft".len()],
        b"synthetic draft"
    );
    read(&store, &host, &owner, b"synthetic draft");
    rejected(
        store.begin_write(
            &host,
            &mut owner,
            &vec![0; MAX_PLAINTEXT_BYTES + 1],
            Compression::Disabled,
        ),
        ProtectionError::InvalidInput,
    );
    assert_eq!(store.revision(), 1);
    read(&store, &host, &owner, b"synthetic draft");
    assert_eq!(write(&mut store, &host, &mut owner, b""), 2);
    // The outer input rejection did not reach seal or consume a nonce.
    assert_eq!(
        u64::from_be_bytes(current(&store).nonce[4..].try_into().unwrap()),
        2
    );
    read(&store, &host, &owner, b"");

    let mut largest_owner = KeyOwner::new().unwrap();
    let mut largest_store =
        RecordStore::new(&host, &mut largest_owner, PLUGIN, &"a".repeat(64)).unwrap();
    largest_owner.unlock().unwrap();
    let largest = vec![0x42; MAX_PLAINTEXT_BYTES];
    assert_eq!(
        write(&mut largest_store, &host, &mut largest_owner, &largest),
        1
    );
    assert_eq!(
        current(&largest_store).ciphertext.len(),
        MAX_PLAINTEXT_BYTES + crate::ENCODED_HEADER_BYTES + 16
    );
    read(&largest_store, &host, &largest_owner, &largest);
    read(&store, &host, &owner, b"");
    drop(largest_store);
    rejected(
        RecordStore::new(&host, &mut largest_owner, PLUGIN, RECORD),
        ProtectionError::KeyOwnerBound,
    );
}

#[test]
fn competing_edits_and_old_reads_cannot_overwrite_or_release_a_new_revision() {
    let (host, mut owner, mut store) = setup();
    let first = store
        .begin_write(&host, &mut owner, b"original", Compression::Disabled)
        .unwrap();
    let competing_first = store
        .begin_write(
            &host,
            &mut owner,
            b"competing first record",
            Compression::Disabled,
        )
        .unwrap();
    assert_eq!(store.revision(), 0);
    rejected(
        store.begin_read(&host, &owner),
        ProtectionError::RecordMissing,
    );
    assert_eq!(store.commit_write(&host, &owner, first).unwrap(), 1);
    rejected(
        store.commit_write(&host, &owner, competing_first),
        ProtectionError::RevisionConflict,
    );
    assert_eq!(store.revision(), 1);
    read(&store, &host, &owner, b"original");
    let first_edit = store
        .begin_write(&host, &mut owner, b"accepted edit", Compression::Disabled)
        .unwrap();
    let competing_edit = store
        .begin_write(&host, &mut owner, b"stale edit", Compression::Disabled)
        .unwrap();
    let old_read = store.begin_read(&host, &owner).unwrap();
    read(&store, &host, &owner, b"original");
    assert_eq!(store.revision(), 1);

    assert_eq!(store.commit_write(&host, &owner, first_edit).unwrap(), 2);
    rejected(
        store.commit_write(&host, &owner, competing_edit),
        ProtectionError::RevisionConflict,
    );
    rejected(
        store.finish_read(&host, &owner, old_read),
        ProtectionError::RevisionConflict,
    );
    assert_eq!(store.revision(), 2);
    read(&store, &host, &owner, b"accepted edit");

    let abandoned_edit = store
        .begin_write(&host, &mut owner, b"abandoned edit", Compression::Disabled)
        .unwrap();
    let current_read = store.begin_read(&host, &owner).unwrap();
    drop(abandoned_edit);
    assert_eq!(store.revision(), 2);
    assert_eq!(
        store
            .finish_read(&host, &owner, current_read)
            .unwrap()
            .as_slice(),
        b"accepted edit"
    );
    assert_eq!(
        write(&mut store, &host, &mut owner, b"fresh edit after conflict"),
        3
    );
    read(&store, &host, &owner, b"fresh edit after conflict");
}

#[test]
fn locking_invalidates_in_flight_results_without_reviving_them_after_unlock() {
    let (host, mut owner, mut store) = setup();
    assert_eq!(write(&mut store, &host, &mut owner, b"original"), 1);
    let locked_write = store
        .begin_write(
            &host,
            &mut owner,
            b"must not replace",
            Compression::Disabled,
        )
        .unwrap();
    let locked_read = store.begin_read(&host, &owner).unwrap();
    let old_write = store
        .begin_write(&host, &mut owner, b"must not revive", Compression::Disabled)
        .unwrap();
    let old_read = store.begin_read(&host, &owner).unwrap();
    owner.lock();
    rejected(
        store.commit_write(&host, &owner, locked_write),
        ProtectionError::Locked,
    );
    rejected(
        store.finish_read(&host, &owner, locked_read),
        ProtectionError::Locked,
    );
    rejected(store.begin_read(&host, &owner), ProtectionError::Locked);
    rejected(
        store.begin_write(&host, &mut owner, b"locked edit", Compression::Disabled),
        ProtectionError::Locked,
    );
    owner.unlock().unwrap();
    rejected(
        store.commit_write(&host, &owner, old_write),
        ProtectionError::StaleOperation,
    );
    rejected(
        store.finish_read(&host, &owner, old_read),
        ProtectionError::StaleOperation,
    );
    assert_eq!(store.revision(), 1);
    read(&store, &host, &owner, b"original");

    let pending = store
        .begin_write(
            &host,
            &mut owner,
            b"new authorized draft",
            Compression::Disabled,
        )
        .unwrap();
    let identity = owner.identity;
    let mut moved_owner = owner;
    assert_eq!(moved_owner.identity, identity);
    moved_owner.unlock().unwrap(); // A repeated unlock must not invalidate valid work.
    assert_eq!(store.commit_write(&host, &moved_owner, pending).unwrap(), 2);
    assert_eq!(
        u64::from_be_bytes(current(&store).nonce[4..].try_into().unwrap()),
        3
    );
    let delivered = store
        .finish_read(
            &host,
            &moved_owner,
            store.begin_read(&host, &moved_owner).unwrap(),
        )
        .unwrap();
    moved_owner.lock();
    // Locking cannot revoke plaintext already legitimately delivered.
    assert_eq!(delivered.as_slice(), b"new authorized draft");
    moved_owner.unlock().unwrap();
    read(&store, &host, &moved_owner, b"new authorized draft");
}

#[test]
fn losing_the_key_owner_cannot_initialize_replace_or_deliver_existing_store_results() {
    for committed in [false, true] {
        let (
            host,
            mut store,
            original,
            finish_while_locked,
            finish_after_unlock,
            pending_read,
            old_identity,
        ) = {
            let (host, mut owner, mut store) = setup();
            let mut unrelated_owner = KeyOwner::new().unwrap();
            rejected(
                store.begin_write(
                    &host,
                    &mut unrelated_owner,
                    b"wrong live owner",
                    Compression::Disabled,
                ),
                ProtectionError::WrongKeyOwner,
            );
            rejected(
                store.begin_read(&host, &unrelated_owner),
                ProtectionError::WrongKeyOwner,
            );
            let abandoned = store
                .begin_write(
                    &host,
                    &mut owner,
                    b"original owner remains usable",
                    Compression::Disabled,
                )
                .unwrap();
            drop(abandoned);
            assert!(store.current.is_none());
            let original = if committed {
                assert_eq!(
                    write(&mut store, &host, &mut owner, b"original owner bytes"),
                    1
                );
                Some(copy_record(current(&store)))
            } else {
                None
            };
            let finish_while_locked = store
                .begin_write(
                    &host,
                    &mut owner,
                    b"must not use another locked owner",
                    Compression::Disabled,
                )
                .unwrap();
            let finish_after_unlock = store
                .begin_write(
                    &host,
                    &mut owner,
                    b"must not replace after changing owner",
                    Compression::Disabled,
                )
                .unwrap();
            let pending_read = committed.then(|| store.begin_read(&host, &owner).unwrap());
            (
                host,
                store,
                original,
                finish_while_locked,
                finish_after_unlock,
                pending_read,
                owner.identity,
            )
        };

        let mut replacement_owner = KeyOwner::new().unwrap();
        assert_ne!(replacement_owner.identity, old_identity);
        assert!(!replacement_owner.bound);
        // Wrong owner takes priority over its lock; no missing-state probe or seal.
        rejected(
            store.begin_read(&host, &replacement_owner),
            ProtectionError::WrongKeyOwner,
        );
        rejected(
            store.begin_write(
                &host,
                &mut replacement_owner,
                b"must not initialize",
                Compression::Disabled,
            ),
            ProtectionError::WrongKeyOwner,
        );
        rejected(
            store.commit_write(&host, &replacement_owner, finish_while_locked),
            ProtectionError::WrongKeyOwner,
        );
        replacement_owner.unlock().unwrap();
        rejected(
            store.begin_read(&host, &replacement_owner),
            ProtectionError::WrongKeyOwner,
        );
        rejected(
            store.begin_write(
                &host,
                &mut replacement_owner,
                b"must not overwrite",
                Compression::Disabled,
            ),
            ProtectionError::WrongKeyOwner,
        );
        rejected(
            store.commit_write(&host, &replacement_owner, finish_after_unlock),
            ProtectionError::WrongKeyOwner,
        );
        if let Some(pending_read) = pending_read {
            rejected(
                store.finish_read(&host, &replacement_owner, pending_read),
                ProtectionError::WrongKeyOwner,
            );
        }
        assert_eq!(store.revision(), u64::from(committed));
        match original {
            Some(original) => {
                assert_eq!(current(&store).nonce, original.nonce);
                assert_eq!(current(&store).ciphertext, original.ciphertext);
            }
            None => assert!(store.current.is_none()),
        }
        assert!(!replacement_owner.bound);

        // The new owner remains usable only for a new Store of its own.
        let mut replacement_store =
            RecordStore::new(&host, &mut replacement_owner, PLUGIN, RECORD).unwrap();
        assert_eq!(
            write(
                &mut replacement_store,
                &host,
                &mut replacement_owner,
                b"new owner bytes"
            ),
            1
        );
        assert_eq!(current(&replacement_store).nonce, [0; 12]);
        read(
            &replacement_store,
            &host,
            &replacement_owner,
            b"new owner bytes",
        );
        rejected(
            store.begin_read(&host, &replacement_owner),
            ProtectionError::WrongKeyOwner,
        );
        assert_eq!(store.revision(), u64::from(committed));
    }
}

#[test]
fn revocation_disable_and_reinstallation_reject_old_results_then_allow_fresh_work() {
    for change in ["revoke", "disable", "reinstall"] {
        let (mut host, mut owner, mut store) = setup();
        assert_eq!(write(&mut store, &host, &mut owner, b"original"), 1);
        let pending_write = store
            .begin_write(&host, &mut owner, b"stale edit", Compression::Disabled)
            .unwrap();
        let pending_read = store.begin_read(&host, &owner).unwrap();
        // Both operations also become stale by revision. Authorization wins.
        assert_eq!(
            write(&mut store, &host, &mut owner, b"current authorized edit"),
            2
        );
        match change {
            "revoke" => host
                .decide(PLUGIN, Capability::RecordWrite, Consent::Deny, TTL)
                .unwrap(),
            "disable" => host.disable(PLUGIN).unwrap(),
            "reinstall" => {
                host.uninstall(PLUGIN).unwrap();
                host.install(Manifest::parse(MANIFEST).unwrap()).unwrap();
            }
            _ => unreachable!(),
        }
        // Even a new grant before finishing must not revive either old result.
        authorize(&mut host);
        rejected(
            store.commit_write(&host, &owner, pending_write),
            ProtectionError::Authorization(HostError::StaleTicket),
        );
        rejected(
            store.finish_read(&host, &owner, pending_read),
            ProtectionError::Authorization(HostError::StaleTicket),
        );
        assert_eq!(store.revision(), 2);
        read(&store, &host, &owner, b"current authorized edit");
        assert_eq!(
            write(&mut store, &host, &mut owner, b"new authorized edit"),
            3
        );
        read(&store, &host, &owner, b"new authorized edit");
    }
}

#[test]
fn authenticated_failures_preserve_the_current_record_and_new_operations_recover() {
    let (host, mut owner, mut store) = setup();
    assert_eq!(
        write(&mut store, &host, &mut owner, b"original synthetic bytes"),
        1
    );
    let original = copy_record(current(&store));
    let mut independent_owner = KeyOwner::new().unwrap();
    let mut independent_store =
        RecordStore::new(&host, &mut independent_owner, PLUGIN, RECORD).unwrap();
    independent_owner.unlock().unwrap();
    write(
        &mut independent_store,
        &host,
        &mut independent_owner,
        b"independent record",
    );
    let independent = copy_record(current(&independent_store));
    independent_store.current.as_mut().unwrap().protected = copy_record(&original);
    rejected(
        independent_store.begin_read(&host, &independent_owner),
        ProtectionError::Integrity,
    );
    assert_eq!(independent_store.revision(), 1);
    independent_store.current.as_mut().unwrap().protected = independent;
    read(
        &independent_store,
        &host,
        &independent_owner,
        b"independent record",
    );
    read(&store, &host, &owner, b"original synthetic bytes");

    let corruptions = [
        ProtectedRecord {
            nonce: [0xff; 12],
            ciphertext: original.ciphertext.clone(),
        },
        ProtectedRecord {
            nonce: original.nonce,
            ciphertext: {
                let mut bytes = original.ciphertext.clone();
                bytes[0] ^= 1;
                bytes
            },
        },
        ProtectedRecord {
            nonce: original.nonce,
            ciphertext: original.ciphertext[..15].to_vec(),
        },
        ProtectedRecord {
            nonce: original.nonce,
            ciphertext: vec![0; MAX_PLAINTEXT_BYTES + crate::ENCODED_HEADER_BYTES + 17],
        },
    ];
    for corrupt in corruptions {
        store.current.as_mut().unwrap().protected = corrupt;
        let damaged = copy_record(current(&store));
        rejected(store.begin_read(&host, &owner), ProtectionError::Integrity);
        assert_eq!(store.revision(), 1);
        assert_eq!(current(&store).nonce, damaged.nonce);
        assert_eq!(current(&store).ciphertext, damaged.ciphertext);
        store.current.as_mut().unwrap().protected = copy_record(&original);
        read(&store, &host, &owner, b"original synthetic bytes");
    }
    assert_eq!(
        store.associated_data.as_slice(),
        b"Ekdys M1 memory protection\x01\x00\x14dev.ekdys.protection\x00\x05draft"
    );
    // The same key cannot authenticate bytes under a different record target.
    let original_data = std::mem::replace(
        &mut store.associated_data,
        b"Ekdys M1 memory protection\x01\x00\x14dev.ekdys.protection\x00\x05other".to_vec(),
    );
    rejected(store.begin_read(&host, &owner), ProtectionError::Integrity);
    store.associated_data = original_data;
    rejected(
        owner.key.open(
            b"Ekdys M1 memory protection\x01\x00\x14dev.other.protection\x00\x05draft",
            current(&store),
        ),
        ProtectionError::Integrity,
    );
    read(&store, &host, &owner, b"original synthetic bytes");
    assert_eq!(write(&mut store, &host, &mut owner, b"recovered edit"), 2);
    read(&store, &host, &owner, b"recovered edit");
    // Direct test-only rollback remains authentic: AEAD alone does not prevent it.
    let recovered = std::mem::replace(&mut store.current.as_mut().unwrap().protected, original);
    read(&store, &host, &owner, b"original synthetic bytes");
    store.current.as_mut().unwrap().protected = recovered;
    assert_eq!(store.revision(), 2);
    read(&store, &host, &owner, b"recovered edit");
}

#[test]
fn different_stores_and_epoch_exhaustion_never_release_pending_results() {
    let (host, mut owner, mut store) = setup();
    assert_eq!(write(&mut store, &host, &mut owner, b"original"), 1);
    let pending_read = store.begin_read(&host, &owner).unwrap();
    let pending_write = store
        .begin_write(&host, &mut owner, b"wrong owner", Compression::Disabled)
        .unwrap();
    let mut other_owner = KeyOwner::new().unwrap();
    let mut other_store = RecordStore::new(&host, &mut other_owner, PLUGIN, RECORD).unwrap();
    other_owner.unlock().unwrap();
    rejected(
        other_store.finish_read(&host, &other_owner, pending_read),
        ProtectionError::StaleOperation,
    );
    rejected(
        other_store.commit_write(&host, &other_owner, pending_write),
        ProtectionError::StaleOperation,
    );
    assert!(other_store.current.is_none());

    // Matching unlock generations cannot transfer ownership of pending work.
    assert_eq!(owner.epoch, other_owner.epoch);
    let original = copy_record(current(&store));
    let pending_read = store.begin_read(&host, &owner).unwrap();
    let pending_write = store
        .begin_write(
            &host,
            &mut owner,
            b"must not commit with another owner",
            Compression::Disabled,
        )
        .unwrap();
    rejected(
        store.commit_write(&host, &other_owner, pending_write),
        ProtectionError::WrongKeyOwner,
    );
    rejected(
        store.finish_read(&host, &other_owner, pending_read),
        ProtectionError::WrongKeyOwner,
    );
    rejected(
        store.begin_read(&host, &other_owner),
        ProtectionError::WrongKeyOwner,
    );
    rejected(
        store.begin_write(
            &host,
            &mut other_owner,
            b"must not replace the key",
            Compression::Disabled,
        ),
        ProtectionError::WrongKeyOwner,
    );
    assert_eq!(store.revision(), 1);
    assert_eq!(current(&store).nonce, original.nonce);
    assert_eq!(current(&store).ciphertext, original.ciphertext);
    read(&store, &host, &owner, b"original");
    assert_eq!(write(&mut store, &host, &mut owner, b"original"), 2);

    let mut other_host = installed_host();
    authorize(&mut other_host);
    let pending = store
        .begin_write(&host, &mut owner, b"wrong host", Compression::Disabled)
        .unwrap();
    rejected(
        store.commit_write(&other_host, &owner, pending),
        ProtectionError::WrongHost,
    );
    assert_eq!(store.revision(), 2);
    read(&store, &host, &owner, b"original");
    owner.lock();
    owner.epoch = u64::MAX - 1;
    owner.unlock().unwrap();
    let pending = store.begin_read(&host, &owner).unwrap();
    owner.lock();
    for _ in 0..2 {
        rejected(owner.unlock(), ProtectionError::GenerationExhausted);
        rejected(store.begin_read(&host, &owner), ProtectionError::Locked);
    }
    rejected(
        store.finish_read(&host, &owner, pending),
        ProtectionError::Locked,
    );
    assert_eq!(store.revision(), 2);
    // Independent management/replacement still works without reviving old keys.
    assert_eq!(
        write(
            &mut other_store,
            &host,
            &mut other_owner,
            b"independent record"
        ),
        1
    );
    read(&other_store, &host, &other_owner, b"independent record");
}

#[test]
fn identical_plugin_grants_on_another_host_cannot_rebind_an_existing_store() {
    let (mut host, mut owner, mut store) = setup();
    let mut other_host = installed_host();
    authorize(&mut other_host);
    rejected(
        store.begin_read(&other_host, &owner),
        ProtectionError::WrongHost,
    );
    rejected(
        store.begin_write(
            &other_host,
            &mut owner,
            b"must not initialize from another host",
            Compression::Disabled,
        ),
        ProtectionError::WrongHost,
    );
    assert_eq!(store.revision(), 0);
    assert!(store.current.is_none());

    assert_eq!(
        write(&mut store, &host, &mut owner, b"original host record"),
        1
    );
    read(&store, &host, &owner, b"original host record");
    rejected(
        store.begin_read(&other_host, &owner),
        ProtectionError::WrongHost,
    );
    rejected(
        store.begin_write(
            &other_host,
            &mut owner,
            b"must not use another host's grant",
            Compression::Disabled,
        ),
        ProtectionError::WrongHost,
    );
    let pending_read = store.begin_read(&host, &owner).unwrap();
    let pending_write = store
        .begin_write(
            &host,
            &mut owner,
            b"must not cross hosts",
            Compression::Disabled,
        )
        .unwrap();
    rejected(
        store.finish_read(&other_host, &owner, pending_read),
        ProtectionError::WrongHost,
    );
    rejected(
        store.commit_write(&other_host, &owner, pending_write),
        ProtectionError::WrongHost,
    );
    assert_eq!(store.revision(), 1);
    read(&store, &host, &owner, b"original host record");

    host.decide(PLUGIN, Capability::RecordWrite, Consent::Deny, TTL)
        .unwrap();
    rejected(
        store.begin_read(&host, &owner),
        ProtectionError::Authorization(HostError::Disabled),
    );
    rejected(
        store.begin_read(&other_host, &owner),
        ProtectionError::WrongHost,
    );
    rejected(
        store.begin_write(
            &other_host,
            &mut owner,
            b"must not bypass original revocation",
            Compression::Disabled,
        ),
        ProtectionError::WrongHost,
    );
    owner.lock();
    rejected(
        store.begin_read(&other_host, &owner),
        ProtectionError::Locked,
    );
    owner.unlock().unwrap();
    rejected(
        store.begin_read(&other_host, &owner),
        ProtectionError::WrongHost,
    );
    rejected(
        store.begin_write(
            &other_host,
            &mut owner,
            b"unlock must not rebind the host",
            Compression::Disabled,
        ),
        ProtectionError::WrongHost,
    );
    assert_eq!(store.revision(), 1);

    authorize(&mut host);
    let pending_read = store.begin_read(&host, &owner).unwrap();
    let moved_host = host;
    assert_eq!(
        store
            .finish_read(&moved_host, &owner, pending_read)
            .unwrap()
            .as_slice(),
        b"original host record"
    );
    assert_eq!(
        write(
            &mut store,
            &moved_host,
            &mut owner,
            b"fresh original host edit"
        ),
        2
    );
    // Only the initial write, the rejected cross-Host commit candidate and
    // this legal edit reached seal. Rejected cross-Host begins consumed none.
    assert_eq!(
        u64::from_be_bytes(current(&store).nonce[4..].try_into().unwrap()),
        2
    );
    read(&store, &moved_host, &owner, b"fresh original host edit");

    let mut independent_owner = KeyOwner::new().unwrap();
    let mut independent =
        RecordStore::new(&other_host, &mut independent_owner, PLUGIN, RECORD).unwrap();
    independent_owner.unlock().unwrap();
    assert_eq!(
        write(
            &mut independent,
            &other_host,
            &mut independent_owner,
            b"other host record"
        ),
        1
    );
    read(
        &independent,
        &other_host,
        &independent_owner,
        b"other host record",
    );
    read(&store, &moved_host, &owner, b"fresh original host edit");
}

#[test]
fn revision_exhaustion_preserves_the_last_committed_record_and_existing_reads() {
    let (host, mut owner, mut store) = setup();
    assert_eq!(write(&mut store, &host, &mut owner, b"original"), 1);
    store.current.as_mut().unwrap().revision = u64::MAX - 1;
    let last = store
        .begin_write(
            &host,
            &mut owner,
            b"last committed record",
            Compression::Disabled,
        )
        .unwrap();
    let competing = store
        .begin_write(
            &host,
            &mut owner,
            b"must not replace",
            Compression::Disabled,
        )
        .unwrap();
    let old_read = store.begin_read(&host, &owner).unwrap();
    assert_eq!(store.commit_write(&host, &owner, last).unwrap(), u64::MAX);
    rejected(
        store.commit_write(&host, &owner, competing),
        ProtectionError::RevisionConflict,
    );
    rejected(
        store.finish_read(&host, &owner, old_read),
        ProtectionError::RevisionConflict,
    );
    for _ in 0..2 {
        rejected(
            store.begin_write(
                &host,
                &mut owner,
                b"revision cannot wrap",
                Compression::Disabled,
            ),
            ProtectionError::RevisionExhausted,
        );
        assert_eq!(store.revision(), u64::MAX);
        read(&store, &host, &owner, b"last committed record");
    }
    owner.lock();
    owner.unlock().unwrap();
    rejected(
        store.begin_write(
            &host,
            &mut owner,
            b"unlock must not reset revision",
            Compression::Disabled,
        ),
        ProtectionError::RevisionExhausted,
    );
    // Rejected exhausted writes never enter seal: only the original, last and
    // competing candidates have consumed nonces before this private probe.
    let probe = owner
        .key
        .seal(
            &store.associated_data,
            codec::encode(b"synthetic nonce probe", Compression::Disabled).unwrap(),
        )
        .unwrap();
    assert_eq!(u64::from_be_bytes(probe.nonce[4..].try_into().unwrap()), 3);
    read(&store, &host, &owner, b"last committed record");
    let mut independent_owner = KeyOwner::new().unwrap();
    let mut independent = RecordStore::new(&host, &mut independent_owner, PLUGIN, RECORD).unwrap();
    independent_owner.unlock().unwrap();
    assert_eq!(
        write(
            &mut independent,
            &host,
            &mut independent_owner,
            b"independent record"
        ),
        1
    );
    read(
        &independent,
        &host,
        &independent_owner,
        b"independent record",
    );
}

mod access;
mod compression;
