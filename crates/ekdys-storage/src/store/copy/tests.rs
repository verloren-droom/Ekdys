//! Native copy transactions, including a real deferred COMMIT rejection.
//! Synthetic keys remain with this test owner; these tests do not prove custody.

use super::*;
use crate::store::tests::RejectedTransactions;
use crate::{Limits, MAX_RECORD_BYTES, SealedKey};
use ekdys_core::{Capability, Consent, Manifest, Permission};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::config::DbConfig;
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf, time::Duration};
use zeroize::Zeroizing;

mod cancellation;

const PLUGIN: &str = "dev.ekdys.copy-transaction";
const RECORD: &str = "draft:edited";
const ORIGINAL: &[u8] = b"EKDYS_SYNTHETIC_COPY_ORIGINAL";
const CURRENT: &[u8] = b"EKDYS_SYNTHETIC_COPY_CURRENT";
const UPDATED: &[u8] = b"EKDYS_SYNTHETIC_COPY_UPDATED";
const EPOCH: u64 = 1;

struct Fixture {
    directory: PathBuf,
    context: Context,
    root: Zeroizing<[u8; 32]>,
    source_key: SealedKey,
    copy_key: SealedKey,
}

impl Fixture {
    fn new() -> Self {
        let random = SystemRandom::new();
        let mut root = Zeroizing::new([0; 32]);
        let mut identifier = [0; 16];
        let mut store_id = [0; 16];
        random.fill(root.as_mut()).unwrap();
        random.fill(&mut identifier).unwrap();
        random.fill(&mut store_id).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "ekdys-copy-transaction-{:032x}",
            u128::from_ne_bytes(identifier)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        for name in ["source", "copy", "recovered"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(directory.join(name))
                .unwrap();
        }
        let context = Context::new(
            store_id,
            PLUGIN,
            "subject:synthetic",
            Limits::new(4, 4 * MAX_RECORD_BYTES as u64).unwrap(),
        )
        .unwrap();
        let source_key = SealedKey::generate(Zeroizing::new(*root), &context, EPOCH).unwrap();
        let copy_key = SealedKey::generate(Zeroizing::new(*root), &context, EPOCH).unwrap();
        Self {
            directory,
            context,
            root,
            source_key,
            copy_key,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name).join("records.db")
    }

    fn key(&self, source: bool) -> DataKey {
        let envelope = if source {
            &self.source_key
        } else {
            &self.copy_key
        };
        SealedKey::open(
            envelope.as_bytes(),
            &envelope.hash(),
            Zeroizing::new(*self.root),
            &self.context,
            EPOCH,
        )
        .unwrap()
    }

    fn create(&self, host: &Host) -> Store {
        Store::create(
            &self.path("source"),
            self.key(true),
            self.context.clone(),
            host,
        )
        .unwrap()
    }

    fn open(&self, name: &str, host: &Host) -> Store {
        Store::open(
            &self.path(name),
            self.key(name == "source"),
            self.context.clone(),
            host,
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).expect("remove only the owned native-copy fixture");
    }
}

fn authorized_host() -> Host {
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
                purpose: "Copy and recover synthetic private drafts with native transactions"
                    .into(),
                required: true,
            })
            .collect(),
    })
    .unwrap();
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        host.decide(PLUGIN, capability, Consent::Allow, Duration::from_secs(60))
            .unwrap();
    }
    host.enable(PLUGIN).unwrap();
    host
}

fn write(store: &mut Store, host: &Host, expected: Option<u64>, value: &[u8]) -> u64 {
    store
        .begin_write(host, RECORD, expected, value, crate::Compression::Disabled)
        .unwrap()
        .commit(host)
        .unwrap()
}

fn expect_record(store: &mut Store, host: &Host, revision: u64, expected: &[u8]) {
    let record = store
        .begin_read(host, RECORD)
        .unwrap()
        .finish(host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, revision);
    assert!(record.value.as_slice() == expected, "copy_record_mismatch");
}

fn expect_usage(store: &Store, expected: Usage) {
    assert!(store.usage == expected, "copy_owner_usage_mismatch");
    assert!(
        validate_context(store.connection().unwrap(), &store.context).unwrap() == expected,
        "copy_persisted_usage_mismatch"
    );
}

#[test]
fn copy_preserves_global_revision_after_repeated_edits_and_independent_reopen() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.create(&host);
    assert_eq!(write(&mut source, &host, None, ORIGINAL), 1);
    assert_eq!(write(&mut source, &host, Some(1), ORIGINAL), 2);
    assert_eq!(write(&mut source, &host, Some(2), CURRENT), 3);
    assert_eq!(
        source
            .begin_write(
                &host,
                "draft:empty",
                None,
                &[],
                crate::Compression::Disabled
            )
            .unwrap()
            .commit(&host)
            .unwrap(),
        4
    );
    let expected = source.usage;
    assert_eq!(expected.revision, 5);
    assert_eq!(expected.records, 2);
    let mut copied = source
        .begin_copy(&host, &fixture.path("copy"), fixture.key(false), &|| false)
        .unwrap()
        .commit(&host)
        .unwrap();
    expect_usage(&source, expected);
    expect_usage(&copied, expected);
    expect_record(&mut copied, &host, 3, CURRENT);
    let empty = copied
        .begin_read(&host, "draft:empty")
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(empty.revision, 4);
    assert!(empty.value.is_empty());
    copied.close().unwrap();
    drop(copied);
    source.close().unwrap();
    drop(source);

    let new_host = authorized_host();
    let mut copied = fixture.open("copy", &new_host);
    expect_usage(&copied, expected);
    assert_eq!(write(&mut copied, &new_host, Some(3), UPDATED), 4);
    assert_eq!(copied.usage.revision, expected.revision + 1);
    copied.close().unwrap();
    drop(copied);
    let mut source = fixture.open("source", &new_host);
    expect_usage(&source, expected);
    expect_record(&mut source, &new_host, 3, CURRENT);
    source.close().unwrap();
    drop(source);
}

#[test]
fn empty_copy_is_complete_and_reopens_before_its_first_business_write() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.create(&host);
    let expected = source.usage;
    assert_eq!(expected.revision, 1);
    assert_eq!(expected.records, 0);
    assert_eq!(expected.bytes, 0);
    let mut copied = source
        .begin_copy(&host, &fixture.path("copy"), fixture.key(false), &|| false)
        .unwrap()
        .commit(&host)
        .unwrap();
    expect_usage(&copied, expected);
    assert!(
        copied
            .begin_read(&host, RECORD)
            .unwrap()
            .finish(&host)
            .unwrap()
            .is_none()
    );
    copied.close().unwrap();
    drop(copied);
    source.close().unwrap();
    drop(source);

    let new_host = authorized_host();
    let mut copied = fixture.open("copy", &new_host);
    expect_usage(&copied, expected);
    assert_eq!(write(&mut copied, &new_host, None, UPDATED), 1);
    assert_eq!(copied.usage.revision, 2);
    expect_record(&mut copied, &new_host, 1, UPDATED);
    copied.close().unwrap();
    drop(copied);
    let mut source = fixture.open("source", &new_host);
    expect_usage(&source, expected);
    source.close().unwrap();
    drop(source);
}

#[test]
fn native_copy_commit_failure_preserves_source_and_requires_new_owner_reconciliation() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.create(&host);
    assert_eq!(write(&mut source, &host, None, ORIGINAL), 1);
    assert_eq!(write(&mut source, &host, Some(1), CURRENT), 2);
    let expected = source.usage;
    let pending = source
        .begin_copy(&host, &fixture.path("copy"), fixture.key(false), &|| false)
        .unwrap();
    let target = pending
        .destination
        .as_ref()
        .unwrap()
        .connection
        .as_ref()
        .unwrap();
    assert!(!target.is_autocommit());
    // PRAGMA foreign_keys cannot enable enforcement inside this active copy
    // transaction. The native db_config operation can, and its actual setting
    // plus foreign_key_check below establish the real deferred engine failure.
    assert!(
        target
            .set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, true)
            .unwrap()
    );
    let enforced: bool = target
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .unwrap();
    assert!(enforced);
    target
        .execute_batch(
            "CREATE TEMP TABLE copy_parent(id INTEGER PRIMARY KEY);
             CREATE TEMP TABLE copy_guard(
                 parent_id INTEGER REFERENCES copy_parent(id) DEFERRABLE INITIALLY DEFERRED
             );
             INSERT INTO copy_guard(parent_id) VALUES(1);",
        )
        .unwrap();
    validate_schema(target).unwrap();
    let invalid_table: String = target
        .query_row("PRAGMA temp.foreign_key_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(invalid_table, "copy_guard");
    assert_eq!(pending.commit(&host).err(), Some("storage_commit_unknown"));

    assert!(matches!(source.state, State::Ready));
    assert!(source.connection().unwrap().is_autocommit());
    expect_usage(&source, expected);
    expect_record(&mut source, &host, 2, CURRENT);
    assert_eq!(write(&mut source, &host, Some(2), UPDATED), 3);
    let recovered_usage = source.usage;
    source.close().unwrap();
    drop(source);

    let new_host = authorized_host();
    assert!(fixture.path("copy").exists());
    let target_error = Store::open(
        &fixture.path("copy"),
        fixture.key(false),
        fixture.context.clone(),
        &new_host,
    )
    .err()
    .expect("the failed target must not be adopted as a complete empty or partial copy");
    assert_ne!(target_error, "storage_busy");
    assert_eq!(target_error, "storage_schema_failed");
    let mut source = fixture.open("source", &new_host);
    expect_usage(&source, recovered_usage);
    expect_record(&mut source, &new_host, 3, UPDATED);
    let mut recovered = source
        .begin_copy(
            &new_host,
            &fixture.path("recovered"),
            fixture.key(false),
            &|| false,
        )
        .unwrap()
        .commit(&new_host)
        .unwrap();
    expect_usage(&recovered, recovered_usage);
    expect_record(&mut recovered, &new_host, 3, UPDATED);
    recovered.close().unwrap();
    drop(recovered);
    source.close().unwrap();
    drop(source);
    let mut confirmed = fixture.open("recovered", &new_host);
    expect_usage(&confirmed, recovered_usage);
    expect_record(&mut confirmed, &new_host, 3, UPDATED);
    confirmed.close().unwrap();
    drop(confirmed);
}

#[test]
fn rejected_source_rollback_retires_once_then_explicit_close_and_fresh_copy_recover() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.create(&host);
    assert_eq!(write(&mut source, &host, None, ORIGINAL), 1);
    assert_eq!(write(&mut source, &host, Some(1), CURRENT), 2);
    let expected = source.usage;
    let rejected = RejectedTransactions::install(source.connection.as_mut().unwrap(), false);
    assert_eq!(
        source
            .begin_copy(&host, &fixture.path("copy"), fixture.key(false), &|| false)
            .err(),
        Some("storage_source_rollback_failed"),
    );
    rejected.assert_attempts(0, 1);
    assert!(matches!(source.state, State::Retired));
    assert!(!source.connection.as_ref().unwrap().is_autocommit());
    assert!(source.usage == expected);
    assert_eq!(
        source.begin_read(&host, RECORD).err(),
        Some("storage_unavailable")
    );
    assert_eq!(
        source.unlock(fixture.key(true), &host),
        Err("storage_unavailable")
    );
    assert_eq!(
        Store::open(
            &fixture.path("source"),
            fixture.key(true),
            fixture.context.clone(),
            &host
        )
        .err(),
        Some("storage_busy"),
    );
    RejectedTransactions::remove(source.connection.as_mut().unwrap());
    source.close().unwrap();
    drop(source);

    let fresh_host = authorized_host();
    assert_eq!(
        Store::open(
            &fixture.path("copy"),
            fixture.key(false),
            fixture.context.clone(),
            &fresh_host
        )
        .err(),
        Some("storage_schema_failed"),
    );
    let mut source = fixture.open("source", &fresh_host);
    expect_usage(&source, expected);
    expect_record(&mut source, &fresh_host, 2, CURRENT);
    assert_eq!(write(&mut source, &fresh_host, Some(2), UPDATED), 3);
    let mut recovered = source
        .begin_copy(
            &fresh_host,
            &fixture.path("recovered"),
            fixture.key(false),
            &|| false,
        )
        .unwrap()
        .commit(&fresh_host)
        .unwrap();
    expect_record(&mut recovered, &fresh_host, 3, UPDATED);
    recovered.close().unwrap();
    drop(recovered);
    source.close().unwrap();
    drop(source);
}

#[test]
fn rejected_target_commit_and_rollback_report_unknown_once_without_retiring_source() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.create(&host);
    assert_eq!(write(&mut source, &host, None, ORIGINAL), 1);
    assert_eq!(write(&mut source, &host, Some(1), CURRENT), 2);
    let expected = source.usage;
    let mut pending = source
        .begin_copy(&host, &fixture.path("copy"), fixture.key(false), &|| false)
        .unwrap();
    let rejected = RejectedTransactions::install(
        pending
            .destination
            .as_mut()
            .unwrap()
            .connection
            .as_mut()
            .unwrap(),
        true,
    );
    assert_eq!(
        pending.commit(&host).err(),
        Some("storage_commit_unknown_rollback_failed")
    );
    rejected.assert_attempts(1, 1);
    assert!(matches!(source.state, State::Ready));
    assert!(source.connection().unwrap().is_autocommit());
    expect_usage(&source, expected);
    expect_record(&mut source, &host, 2, CURRENT);
    assert_eq!(write(&mut source, &host, Some(2), UPDATED), 3);
    source.close().unwrap();
    drop(source);

    let fresh_host = authorized_host();
    assert_eq!(
        Store::open(
            &fixture.path("copy"),
            fixture.key(false),
            fixture.context.clone(),
            &fresh_host
        )
        .err(),
        Some("storage_schema_failed"),
    );
    let mut source = fixture.open("source", &fresh_host);
    let mut recovered = source
        .begin_copy(
            &fresh_host,
            &fixture.path("recovered"),
            fixture.key(false),
            &|| false,
        )
        .unwrap()
        .commit(&fresh_host)
        .unwrap();
    expect_record(&mut recovered, &fresh_host, 3, UPDATED);
    recovered.close().unwrap();
    drop(recovered);
    source.close().unwrap();
    drop(source);
}
