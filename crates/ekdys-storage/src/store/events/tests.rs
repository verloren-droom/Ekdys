//! Native event journeys through the original encrypted Store and Host.

use super::*;
use crate::{Context as StorageContext, DataKey, Limits, MAX_RECORD_BYTES, SealedKey};
use ekdys_core::{Capability, Consent, Manifest, Permission};
use ring::rand::{SecureRandom, SystemRandom};
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf, time::Duration};
use zeroize::Zeroizing;

const PLUGIN: &str = "dev.ekdys.event-storage";
const SUBJECT: &str = "subject:owner";
const ORIGINAL: &[u8] = b"EKDYS_PRIVATE_EVENT_ORIGINAL";
const SECOND: &[u8] = b"EKDYS_PRIVATE_EVENT_SECOND";
const PUBLIC: &[u8] = b"EKDYS_PRIVATE_PUBLIC_RECORD";
const EPOCH: u64 = 1;

struct Fixture {
    directory: PathBuf,
    context: StorageContext,
    root: Zeroizing<[u8; 32]>,
    source_key: SealedKey,
    target_key: SealedKey,
}

impl Fixture {
    fn new(records: u32, bytes: u64) -> Self {
        let random = SystemRandom::new();
        let mut root = Zeroizing::new([0; 32]);
        let mut identifier = [0; 16];
        let mut store_id = [0; 16];
        random.fill(root.as_mut()).unwrap();
        random.fill(&mut identifier).unwrap();
        random.fill(&mut store_id).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "ekdys-event-storage-{:032x}",
            u128::from_ne_bytes(identifier)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        for name in ["source", "target", "backup"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(directory.join(name))
                .unwrap();
        }
        let context = StorageContext::new(
            store_id,
            PLUGIN,
            "events:synthetic",
            Limits::new(records, bytes).unwrap(),
        )
        .unwrap();
        let source_key = SealedKey::generate(Zeroizing::new(*root), &context, EPOCH).unwrap();
        let target_key = SealedKey::generate(Zeroizing::new(*root), &context, EPOCH).unwrap();
        Self {
            directory,
            context,
            root,
            source_key,
            target_key,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name).join("records.db")
    }

    fn key(&self, name: &str) -> DataKey {
        let sealed = if name == "source" {
            &self.source_key
        } else {
            &self.target_key
        };
        SealedKey::open(
            sealed.as_bytes(),
            &sealed.hash(),
            Zeroizing::new(*self.root),
            &self.context,
            EPOCH,
        )
        .unwrap()
    }

    fn create(&self, host: &Host) -> Store {
        Store::create(
            &self.path("source"),
            self.key("source"),
            self.context.clone(),
            host,
        )
        .unwrap()
    }

    fn open(&self, name: &str, host: &Host) -> Store {
        Store::open(&self.path(name), self.key(name), self.context.clone(), host).unwrap()
    }

    fn expect_ciphertext(&self, plaintexts: &[&[u8]]) {
        let mut files = 0;
        for name in ["source", "target", "backup"] {
            for entry in fs::read_dir(self.directory.join(name)).unwrap() {
                let path = entry.unwrap().path();
                assert!(path.is_file());
                let ciphertext = fs::read(path).unwrap();
                assert!(!ciphertext.starts_with(b"SQLite format 3\0"));
                for value in plaintexts.iter().copied().chain([
                    PLUGIN.as_bytes(),
                    b"events:synthetic",
                    self.root.as_slice(),
                ]) {
                    assert!(
                        !ciphertext
                            .windows(value.len())
                            .any(|window| window == value),
                        "event_or_context_plaintext_in_database"
                    );
                }
                files += 1;
            }
        }
        assert!(files > 0);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).expect("remove only the owned event-storage fixture");
    }
}

fn fresh_host() -> Host {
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
                purpose: "Publish and recover synthetic private event records".into(),
                required: false,
            })
            .collect(),
    })
    .unwrap();
    host.enable(PLUGIN).unwrap();
    host
}

fn decide(host: &mut Host, capability: Capability, consent: Consent) {
    host.decide(PLUGIN, capability, consent, Duration::from_secs(60))
        .unwrap();
}

fn approve(host: &mut Host) {
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        decide(host, capability, Consent::Allow);
    }
}

fn authorized_host() -> Host {
    let mut host = fresh_host();
    approve(&mut host);
    host
}

fn event_key(value: u8) -> EventKey {
    EventKey::new([0x91; 32], SUBJECT, [value; 16]).unwrap()
}

fn append(store: &mut Store, host: &Host, key: &EventKey, value: &[u8]) {
    assert_eq!(
        store
            .begin_event_write(host, key, value)
            .unwrap()
            .commit(host),
        Ok(1)
    );
}

fn expect_event(store: &mut Store, host: &Host, key: &EventKey, expected: &[u8]) {
    let record = store
        .begin_event_read(host, key)
        .unwrap()
        .finish(host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 1);
    assert!(
        record.value.as_slice() == expected,
        "committed_event_mismatch"
    );
}

fn expect_absent(store: &mut Store, host: &Host, key: &EventKey) {
    assert!(
        store
            .begin_event_read(host, key)
            .unwrap()
            .finish(host)
            .unwrap()
            .is_none()
    );
}

#[test]
fn event_keys_remain_append_only_isolated_and_private_after_fresh_authorized_reopen() {
    let fixture = Fixture::new(8, 8 * MAX_RECORD_BYTES as u64);
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let first = event_key(1);
    let reconstructed = event_key(1);
    let other_subject = EventKey::new([0x91; 32], "subject:other", [1; 16]).unwrap();
    let other_package = EventKey::new([0x92; 32], SUBJECT, [1; 16]).unwrap();
    let other_key = event_key(2);
    expect_absent(&mut store, &host, &first);
    append(&mut store, &host, &first, ORIGINAL);
    expect_event(&mut store, &host, &reconstructed, ORIGINAL);
    let usage = store.usage;
    assert_eq!(
        store.begin_event_write(&host, &reconstructed, SECOND).err(),
        Some("storage_revision_conflict")
    );
    assert!(store.usage == usage);
    assert_eq!(
        store.begin_read(&host, &first.record_id).err(),
        Some("storage_invalid_input")
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                &first.record_id,
                Some(1),
                SECOND,
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_invalid_input")
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                &first.record_id,
                None,
                SECOND,
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_invalid_input")
    );
    // Even the public identifier containing all 64 digest digits is distinct
    // from the private event address.
    assert_eq!(
        store
            .begin_write(
                &host,
                &first.record_id[1..],
                None,
                PUBLIC,
                crate::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(2)
    );
    for key in [&other_subject, &other_package, &other_key] {
        expect_absent(&mut store, &host, key);
        append(&mut store, &host, key, SECOND);
    }
    expect_event(&mut store, &host, &first, ORIGINAL);
    store.close().unwrap();
    drop(store);
    fixture.expect_ciphertext(&[ORIGINAL, SECOND, PUBLIC, SUBJECT.as_bytes()]);

    let mut fresh = fresh_host();
    let mut store = fixture.open("source", &fresh);
    assert_eq!(
        store.begin_event_read(&fresh, &first).err(),
        Some("permission_denied")
    );
    assert_eq!(
        store.begin_event_write(&fresh, &event_key(3), SECOND).err(),
        Some("permission_denied")
    );
    approve(&mut fresh);
    for key in [&first, &other_subject, &other_package, &other_key] {
        expect_event(
            &mut store,
            &fresh,
            key,
            if key.record_id == first.record_id {
                ORIGINAL
            } else {
                SECOND
            },
        );
    }
    assert_eq!(
        store.begin_event_read(&host, &first).err(),
        Some("storage_wrong_host")
    );
    let before = store.usage;
    assert_eq!(
        store.begin_event_write(&fresh, &first, ORIGINAL).err(),
        Some("storage_revision_conflict")
    );
    assert!(store.usage == before);
    store.close().unwrap();
    drop(store);

    for subject in [
        "",
        "Subject:owner",
        "subject/owner",
        "subject: owner",
        &"s".repeat(65),
    ] {
        assert_eq!(
            EventKey::new([0x91; 32], subject, [1; 16]).err(),
            Some("storage_invalid_event_key")
        );
    }
    assert!(EventKey::new([0x91; 32], &"s".repeat(64), [1; 16]).is_ok());
    assert_eq!(
        EventKey::new([0; 32], SUBJECT, [1; 16]).err(),
        Some("storage_invalid_event_key")
    );
    assert_eq!(
        EventKey::new([0x91; 32], SUBJECT, [0; 16]).err(),
        Some("storage_invalid_event_key")
    );
    for value in [
        format!("!{}", "a".repeat(63)),
        format!("!{}", "a".repeat(65)),
        format!("!{}", "A".repeat(64)),
        format!("!{}", "g".repeat(64)),
    ] {
        assert!(!crate::model::valid_stored_identifier(&value));
    }
}

#[test]
fn event_and_public_records_share_quotas_without_evicting_committed_events() {
    let fixture = Fixture::new(2, 2 * MAX_RECORD_BYTES as u64);
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let first = event_key(1);
    let next = event_key(2);
    let boundary = Zeroizing::new(vec![b'x'; MAX_RECORD_BYTES]);
    store.check_create_ready(&host).unwrap();
    append(&mut store, &host, &first, &boundary);
    assert_eq!(
        store
            .begin_event_write(&host, &next, &vec![b'x'; MAX_RECORD_BYTES + 1])
            .err(),
        Some("storage_invalid_input")
    );
    store
        .begin_write(
            &host,
            "draft:current",
            None,
            &boundary,
            crate::Compression::Disabled,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    let usage = store.usage;
    assert_eq!(
        store.check_create_ready(&host),
        Err("storage_quota_exceeded")
    );
    assert_eq!(
        store.begin_event_write(&host, &next, ORIGINAL).err(),
        Some("storage_quota_exceeded")
    );
    assert!(store.usage == usage);
    expect_absent(&mut store, &host, &next);
    expect_event(&mut store, &host, &first, &boundary);
    assert_eq!(
        store.begin_event_write(&host, &first, &boundary).err(),
        Some("storage_revision_conflict")
    );
    store.close().unwrap();
    drop(store);
    let fresh = authorized_host();
    let mut store = fixture.open("source", &fresh);
    assert_eq!(
        store.check_create_ready(&fresh),
        Err("storage_quota_exceeded")
    );
    expect_event(&mut store, &fresh, &first, &boundary);
    assert_eq!(
        store.begin_event_write(&fresh, &next, ORIGINAL).err(),
        Some("storage_quota_exceeded")
    );
    store.close().unwrap();
    drop(store);

    let fixture = Fixture::new(4, 7);
    let host = authorized_host();
    let mut store = fixture.create(&host);
    append(&mut store, &host, &first, b"four");
    let draft_revision = store
        .begin_write(
            &host,
            "draft:small",
            None,
            b"tri",
            crate::Compression::Disabled,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    let usage = store.usage;
    // The record slot remains available even when logical bytes are full.
    // Only the final transaction knows the selected value's required space.
    store.check_create_ready(&host).unwrap();
    assert_eq!(
        store.begin_event_write(&host, &next, b"x").err(),
        Some("storage_quota_exceeded")
    );
    assert!(store.usage == usage);
    store
        .begin_write(
            &host,
            "draft:small",
            Some(draft_revision),
            b"",
            crate::Compression::Disabled,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    append(&mut store, &host, &next, b"x");
    expect_event(&mut store, &host, &first, b"four");
    expect_event(&mut store, &host, &next, b"x");
    store.close().unwrap();
    drop(store);
}

#[test]
fn pending_event_reauthorization_and_explicit_cancellation_never_replace_a_committed_event() {
    let fixture = Fixture::new(4, 4 * MAX_RECORD_BYTES as u64);
    let mut host = authorized_host();
    let mut store = fixture.create(&host);
    let first = event_key(1);
    let next = event_key(2);
    append(&mut store, &host, &first, ORIGINAL);
    let reading = store.begin_event_read(&host, &first).unwrap();
    decide(&mut host, Capability::StorageRead, Consent::Deny);
    assert_eq!(reading.finish(&host).err(), Some("stale_ticket"));
    assert_eq!(
        store.begin_event_read(&host, &first).err(),
        Some("permission_denied")
    );
    decide(&mut host, Capability::StorageRead, Consent::Allow);
    expect_event(&mut store, &host, &first, ORIGINAL);

    let usage = store.usage;
    let pending = store.begin_event_write(&host, &next, SECOND).unwrap();
    decide(&mut host, Capability::StorageWrite, Consent::Deny);
    assert_eq!(pending.commit(&host), Err("stale_ticket"));
    assert!(store.usage == usage);
    expect_absent(&mut store, &host, &next);
    decide(&mut host, Capability::StorageWrite, Consent::Allow);
    store
        .begin_event_write(&host, &next, SECOND)
        .unwrap()
        .cancel()
        .unwrap();
    assert!(store.usage == usage);
    expect_absent(&mut store, &host, &next);
    let pending = store.begin_event_write(&host, &next, SECOND).unwrap();
    let other_host = authorized_host();
    assert_eq!(pending.commit(&other_host), Err("storage_wrong_host"));
    assert!(store.usage == usage);
    expect_absent(&mut store, &host, &next);
    append(&mut store, &host, &next, SECOND);
    expect_event(&mut store, &host, &first, ORIGINAL);
    expect_event(&mut store, &host, &next, SECOND);
    store.close().unwrap();
    drop(store);
}

#[test]
fn encrypted_copy_backup_and_handoff_preserve_event_deduplication_with_public_records() {
    let fixture = Fixture::new(8, 8 * MAX_RECORD_BYTES as u64);
    let host = authorized_host();
    let mut source = fixture.create(&host);
    let first = event_key(1);
    let second = event_key(2);
    append(&mut source, &host, &first, ORIGINAL);
    append(&mut source, &host, &second, SECOND);
    source
        .begin_write(
            &host,
            "draft:current",
            None,
            PUBLIC,
            crate::Compression::Disabled,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    let usage = source.usage;
    let mut target = source
        .begin_copy(
            &host,
            &fixture.path("target"),
            fixture.key("target"),
            &|| false,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    assert!(target.usage == usage);
    expect_event(&mut target, &host, &first, ORIGINAL);
    expect_event(&mut target, &host, &second, SECOND);
    assert_eq!(
        target.begin_event_write(&host, &first, ORIGINAL).err(),
        Some("storage_revision_conflict")
    );
    target.close().unwrap();
    drop(target);
    let receipt = source
        .begin_copy(
            &host,
            &fixture.path("backup"),
            fixture.key("backup"),
            &|| false,
        )
        .unwrap()
        .commit_backup(&host)
        .unwrap();
    assert!(receipt.bytes() > 0);
    source
        .begin_handoff(
            &host,
            &fixture.path("target"),
            fixture.key("target"),
            &|| false,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    assert_eq!(
        source.begin_event_read(&host, &first).err(),
        Some("storage_unavailable")
    );
    source.close().unwrap();
    drop(source);

    let fresh = authorized_host();
    for name in ["target", "backup"] {
        let mut store = fixture.open(name, &fresh);
        assert!(store.usage == usage);
        expect_event(&mut store, &fresh, &first, ORIGINAL);
        expect_event(&mut store, &fresh, &second, SECOND);
        let public = store
            .begin_read(&fresh, "draft:current")
            .unwrap()
            .finish(&fresh)
            .unwrap()
            .unwrap();
        assert!(public.value.as_slice() == PUBLIC);
        assert_eq!(
            store.begin_event_write(&fresh, &first, SECOND).err(),
            Some("storage_revision_conflict")
        );
        assert!(store.usage == usage);
        append(&mut store, &fresh, &event_key(3), SECOND);
        expect_event(&mut store, &fresh, &first, ORIGINAL);
        store.close().unwrap();
        drop(store);
    }
    fixture.expect_ciphertext(&[ORIGINAL, SECOND, PUBLIC]);
}
