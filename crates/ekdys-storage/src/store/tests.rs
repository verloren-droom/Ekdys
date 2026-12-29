//! Real SQLCipher transaction failures through the original storage owner.
//! Faults remain private to tests; no production failure injection is exposed.

mod cancellation;
mod close;
mod compression;
mod compression_cost;
mod crash;
mod file_failure;
mod location;
mod paths;
mod range;
mod read_preparation;
mod rewrite;
mod wal;

use super::*;
use crate::{DataKey, Limits, SealedKey};
use ekdys_core::{Consent, Manifest, Permission};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{
    ErrorCode,
    hooks::{AuthAction, AuthContext, Authorization, TransactionOperation},
};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

const PLUGIN: &str = "dev.ekdys.storage-faults";
const RECORD: &str = "draft:private";
const ORIGINAL: &[u8] = b"EKDYS_SYNTHETIC_COMMITTED_DRAFT";
const CANDIDATE: &[u8] = b"EKDYS_SYNTHETIC_UNCOMMITTED_DRAFT";
const RECOVERED: &[u8] = b"EKDYS_SYNTHETIC_RECOVERED_DRAFT";
const KEY_EPOCH: u64 = 1;

struct Fixture {
    directory: PathBuf,
    wrapping_root: Zeroizing<[u8; 32]>,
    sealed_key: SealedKey,
    context: Context,
}

impl Fixture {
    fn new() -> Self {
        Self::with_record_limit(4)
    }

    fn with_record_limit(max_records: u32) -> Self {
        let random = SystemRandom::new();
        let mut wrapping_root = Zeroizing::new([0; 32]);
        let mut store_id = [0; 16];
        let mut directory_id = [0; 16];
        random
            .fill(wrapping_root.as_mut())
            .expect("synthetic wrapping root");
        random
            .fill(&mut store_id)
            .expect("synthetic store identity");
        random
            .fill(&mut directory_id)
            .expect("private fixture directory identity");
        let directory = std::env::temp_dir().join(format!(
            "ekdys-storage-faults-{:032x}",
            u128::from_ne_bytes(directory_id)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .expect("create private native-fault fixture");
        let context = Context::new(
            store_id,
            PLUGIN,
            "subject:synthetic",
            Limits::new(
                max_records,
                u64::from(max_records) * MAX_RECORD_BYTES as u64,
            )
            .unwrap(),
        )
        .unwrap();
        let sealed_key =
            SealedKey::generate(Zeroizing::new(*wrapping_root), &context, KEY_EPOCH).unwrap();
        Self {
            directory,
            wrapping_root,
            sealed_key,
            context,
        }
    }

    fn key(&self) -> DataKey {
        SealedKey::open(
            self.sealed_key.as_bytes(),
            &self.sealed_key.hash(),
            Zeroizing::new(*self.wrapping_root),
            &self.context,
            KEY_EPOCH,
        )
        .unwrap()
    }

    fn create(&self, host: &Host) -> Store {
        Store::create(
            &self.directory.join("records.db"),
            self.key(),
            self.context.clone(),
            host,
        )
        .unwrap()
    }

    fn open(&self, host: &Host) -> Store {
        Store::open(
            &self.directory.join("records.db"),
            self.key(),
            self.context.clone(),
            host,
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).expect("remove only the owned native-fault fixture");
    }
}

fn installed_host() -> Host {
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
                purpose: "Use synthetic encrypted drafts across native transaction failures".into(),
                required: true,
            })
            .collect(),
    })
    .unwrap();
    host
}

fn authorized_host() -> Host {
    let mut host = installed_host();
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
    assert!(
        record.value.as_slice() == expected,
        "storage_fault_record_value_mismatch"
    );
}

#[test]
fn directory_pages_use_the_last_returned_key_and_recheck_read_permission() {
    let fixture = Fixture::with_record_limit(12);
    let mut host = authorized_host();
    let mut store = fixture.create(&host);
    let groups: Vec<_> = (0..10).map(|id| format!("group:{id:02}")).collect();
    for key in groups
        .iter()
        .map(String::as_str)
        .rev()
        .chain(["group0", "other:01"])
    {
        store
            .begin_write(&host, key, None, b"content", crate::Compression::Disabled)
            .unwrap()
            .commit(&host)
            .unwrap();
    }
    let (first, cursor) = store.list_record_keys(&host, "group:", None).unwrap();
    assert_eq!(first, groups[..8]);
    assert_eq!(cursor.as_deref(), Some("group:07"));
    let (last, end) = store
        .list_record_keys(&host, "group:", cursor.as_deref())
        .unwrap();
    assert_eq!(last, groups[8..]);
    assert_eq!(end, None);
    let (matches, next) = store.list_record_keys(&host, "group:0", None).unwrap();
    assert_eq!(matches, groups[..8]);
    let (matches, end) = store
        .list_record_keys(&host, "group:0", next.as_deref())
        .unwrap();
    assert_eq!(matches, groups[8..]);
    assert_eq!(end, None);
    assert_eq!(
        store.list_record_keys(&host, "group:09", None).unwrap(),
        (vec![groups[9].clone()], None)
    );
    assert_eq!(
        store.list_record_keys(&host, "group:", Some("other:01")),
        Err("storage_invalid_input")
    );
    host.disable(PLUGIN).unwrap();
    assert!(
        store
            .list_record_keys(&host, "group:", cursor.as_deref())
            .is_err()
    );
}

#[test]
fn administrative_deletion_checks_bound_store_revision_and_rolls_back_on_cancellation() {
    let fixture = Fixture::new();
    let other = Fixture::new();
    let mut host = authorized_host();
    let mut selected = fixture.create(&host);
    let mut separate = other.create(&host);
    for store in [&mut selected, &mut separate] {
        store
            .begin_write(&host, RECORD, None, ORIGINAL, Compression::Disabled)
            .unwrap()
            .commit(&host)
            .unwrap();
    }
    assert_eq!(
        selected.management_usage(&host).unwrap(),
        (ORIGINAL.len() as u64, None)
    );
    assert_eq!(
        selected.delete_records(&host, 2, &|| Ok(())),
        Err("storage_revision_conflict")
    );
    let event = EventKey::new([1; 32], "subject:synthetic", [2; 16]).unwrap();
    separate
        .begin_event_write(&host, &event, ORIGINAL)
        .unwrap()
        .commit(&host)
        .unwrap();
    host.disable(PLUGIN).unwrap();
    let (bytes, revision) = selected.management_usage(&host).unwrap();
    let revision = revision.unwrap();
    assert_eq!(bytes, ORIGINAL.len() as u64);
    assert_eq!(
        selected.clear_page_cache(&host, &|| Ok(())).unwrap(),
        (bytes, Some(revision)),
    );
    assert_eq!(
        selected.delete_records(&host, revision + 1, &|| Ok(())),
        Err("storage_revision_conflict")
    );
    let checked = std::cell::Cell::new(false);
    assert_eq!(
        selected.delete_records(&host, revision, &|| {
            if checked.replace(true) {
                Err("cancelled")
            } else {
                Ok(())
            }
        }),
        Err("cancelled")
    );
    assert_eq!(
        selected.management_usage(&host).unwrap(),
        (bytes, Some(revision))
    );
    selected
        .delete_records(&host, revision, &|| Ok(()))
        .unwrap();
    assert_eq!(selected.management_usage(&host).unwrap(), (0, None));
    let (other_bytes, other_revision) = separate.management_usage(&host).unwrap();
    assert_eq!(other_bytes, 2 * bytes);
    assert_eq!(
        separate.delete_records(&host, other_revision.unwrap(), &|| Ok(())),
        Err("storage_event_history_retained")
    );
    assert_eq!(
        separate.management_usage(&host).unwrap(),
        (other_bytes, other_revision)
    );
    selected.close().unwrap();
    separate.close().unwrap();
    drop(selected);
    drop(separate);
    let mut reopened = fixture.open(&host);
    assert_eq!(reopened.management_usage(&host).unwrap(), (0, None));
    assert_eq!(reopened.usage.revision as u64, revision + 1);
    reopened.close().unwrap();
}

pub(super) struct RejectedTransactions {
    commits: Arc<AtomicUsize>,
    rollbacks: Arc<AtomicUsize>,
}

impl RejectedTransactions {
    pub(super) fn install(connection: &mut Connection, reject_commit: bool) -> Self {
        let commits = Arc::new(AtomicUsize::new(0));
        let rollbacks = Arc::new(AtomicUsize::new(0));
        let counted_commits = Arc::clone(&commits);
        let counted_rollbacks = Arc::clone(&rollbacks);
        connection
            .authorizer(Some(move |context: AuthContext<'_>| match context.action {
                AuthAction::Transaction {
                    operation: TransactionOperation::Rollback,
                } => {
                    counted_rollbacks.fetch_add(1, Ordering::SeqCst);
                    Authorization::Deny
                }
                // The pinned rusqlite 0.41.1 models SQLite's COMMIT authorizer
                // operation as Unknown; BEGIN/ROLLBACK have explicit variants.
                AuthAction::Transaction {
                    operation: TransactionOperation::Unknown,
                } if reject_commit => {
                    counted_commits.fetch_add(1, Ordering::SeqCst);
                    Authorization::Deny
                }
                _ => Authorization::Allow,
            }))
            .unwrap();
        Self { commits, rollbacks }
    }

    pub(super) fn assert_attempts(&self, commits: usize, rollbacks: usize) {
        assert_eq!(self.commits.load(Ordering::SeqCst), commits);
        assert_eq!(self.rollbacks.load(Ordering::SeqCst), rollbacks);
    }

    pub(super) fn remove(connection: &mut Connection) {
        connection
            .authorizer(None::<fn(AuthContext<'_>) -> Authorization>)
            .unwrap();
    }
}

#[test]
fn denied_commit_and_rollback_report_both_failures_without_retry_before_reconciliation() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let revision = write(&mut store, &host, None, ORIGINAL);
    let usage = store.usage;
    let rejected = RejectedTransactions::install(store.connection.as_mut().unwrap(), true);
    let pending = store
        .begin_write(
            &host,
            RECORD,
            Some(revision),
            CANDIDATE,
            crate::Compression::Disabled,
        )
        .unwrap();
    assert_eq!(
        pending.commit(&host),
        Err("storage_commit_unknown_rollback_failed")
    );
    // Both failures originate from real SQLite authorization, not injected
    // Rust results. No destructor issues a second, unreported rollback.
    rejected.assert_attempts(1, 1);
    assert!(!store.connection.as_ref().unwrap().is_autocommit());
    assert!(matches!(store.state, State::Retired));
    assert!(store.usage == usage, "storage_unknown_commit_usage_changed");
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("storage_unavailable")
    );
    assert_eq!(store.lock(), Err("storage_unavailable"));
    assert_eq!(
        store.unlock(fixture.key(), &host),
        Err("storage_unavailable")
    );
    assert_eq!(
        Store::open(
            &fixture.directory.join("records.db"),
            fixture.key(),
            fixture.context.clone(),
            &host
        )
        .err(),
        Some("storage_busy")
    );
    rejected.assert_attempts(1, 1);

    // Fault removal does not resume the retired owner or retry its candidate.
    // Explicit native close discards the unfinished transaction under its lease.
    RejectedTransactions::remove(store.connection.as_mut().unwrap());
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("storage_unavailable")
    );
    store.close().unwrap();
    drop(store);
    rejected.assert_attempts(1, 1);
    let mut reopened = fixture.open(&host);
    expect_record(&mut reopened, &host, revision, ORIGINAL);
    assert!(reopened.usage == usage, "storage_reconciled_usage_changed");
    assert_eq!(
        write(&mut reopened, &host, Some(revision), RECOVERED),
        revision + 1
    );
    reopened.close().unwrap();
    drop(reopened);
    let mut confirmed = fixture.open(&host);
    expect_record(&mut confirmed, &host, revision + 1, RECOVERED);
    confirmed.close().unwrap();
    drop(confirmed);
}

#[test]
fn denied_cancellation_rolls_back_once_and_requires_explicit_close_before_new_work() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let revision = write(&mut store, &host, None, ORIGINAL);
    let usage = store.usage;
    let rejected = RejectedTransactions::install(store.connection.as_mut().unwrap(), false);
    let pending = store
        .begin_write(
            &host,
            RECORD,
            Some(revision),
            CANDIDATE,
            crate::Compression::Disabled,
        )
        .unwrap();
    assert_eq!(pending.cancel(), Err("storage_rollback_failed"));
    rejected.assert_attempts(0, 1);
    assert!(!store.connection.as_ref().unwrap().is_autocommit());
    assert!(matches!(store.state, State::Retired));
    assert!(store.usage == usage, "storage_failed_cancel_usage_changed");
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(revision),
                RECOVERED,
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_unavailable")
    );
    assert_eq!(store.lock(), Err("storage_unavailable"));
    rejected.assert_attempts(0, 1);
    RejectedTransactions::remove(store.connection.as_mut().unwrap());
    store.close().unwrap();
    drop(store);
    let mut reopened = fixture.open(&host);
    expect_record(&mut reopened, &host, revision, ORIGINAL);
    assert!(reopened.usage == usage, "storage_reconciled_usage_changed");
    assert_eq!(
        write(&mut reopened, &host, Some(revision), RECOVERED),
        revision + 1
    );
    reopened.close().unwrap();
    drop(reopened);
    let mut confirmed = fixture.open(&host);
    expect_record(&mut confirmed, &host, revision + 1, RECOVERED);
    confirmed.close().unwrap();
    drop(confirmed);
}

#[test]
fn denied_initialization_commit_and_rollback_leave_no_usable_database_or_implicit_retry() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let path = fixture.directory.join("records.db");
    let mut location = Location::prepare(&path, true).unwrap();
    location.create().unwrap();
    let key = fixture.key().into_bytes(&fixture.context).unwrap();
    let mut connection = connection::open(&location, key)
        .map_err(|failure| failure.code)
        .unwrap();
    connection::configure_writes(&connection).unwrap();
    let rejected = RejectedTransactions::install(&mut connection, true);
    let ticket = host.begin_call(PLUGIN, Capability::StorageWrite).unwrap();
    assert_eq!(
        Store::initialize(&mut connection, &fixture.context, &host, ticket).err(),
        Some("storage_initialization_unknown_rollback_failed")
    );
    rejected.assert_attempts(1, 1);
    assert!(!connection.is_autocommit());
    assert_eq!(Location::prepare(&path, false).err(), Some("storage_busy"));
    RejectedTransactions::remove(&mut connection);
    let failure = connection::reject(connection, "storage_initialization_unknown_rollback_failed");
    assert_eq!(
        failure.code,
        "storage_initialization_unknown_rollback_failed"
    );
    assert!(failure.connection.is_none());
    drop(location);
    rejected.assert_attempts(1, 1);

    // The failed initialization is retained for explicit reconciliation. It
    // must neither be adopted as valid nor silently replaced by another create.
    assert_eq!(
        Store::open(&path, fixture.key(), fixture.context.clone(), &host).err(),
        Some("storage_schema_failed")
    );
    assert_eq!(
        Store::create(&path, fixture.key(), fixture.context.clone(), &host).err(),
        Some("storage_exists")
    );
    let replacement = fixture.directory.join("recovered.db");
    let mut store =
        Store::create(&replacement, fixture.key(), fixture.context.clone(), &host).unwrap();
    assert_eq!(write(&mut store, &host, None, RECOVERED), 1);
    store.close().unwrap();
    drop(store);
    let mut confirmed =
        Store::open(&replacement, fixture.key(), fixture.context.clone(), &host).unwrap();
    expect_record(&mut confirmed, &host, 1, RECOVERED);
    confirmed.close().unwrap();
    drop(confirmed);
}

#[test]
fn failed_native_commit_retires_owner_until_close_and_authenticated_reconciliation() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let revision = write(&mut store, &host, None, ORIGINAL);
    let usage = store.usage;
    let connection = store.connection().unwrap();
    connection
        .execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TEMP TABLE commit_parent(id INTEGER PRIMARY KEY);
             CREATE TEMP TABLE commit_guard(
                 parent_id INTEGER REFERENCES commit_parent(id) DEFERRABLE INITIALLY DEFERRED
             );
             CREATE TEMP TRIGGER fail_record_commit AFTER UPDATE ON main.ekdys_records
             BEGIN
                 INSERT INTO commit_guard(parent_id) VALUES(1);
             END;",
        )
        .unwrap();
    let foreign_keys: bool = connection
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .unwrap();
    assert!(foreign_keys, "storage_commit_fixture_requires_foreign_keys");
    // The failure is local to this connection; the permanent product schema
    // remains the exact admitted schema and can be reopened independently.
    validate_schema(connection).unwrap();

    let pending = store
        .begin_write(
            &host,
            RECORD,
            Some(revision),
            CANDIDATE,
            crate::Compression::Disabled,
        )
        .unwrap();
    let transaction = pending.transaction.as_ref().unwrap();
    assert!(!transaction.is_autocommit());
    let deferred: i64 = transaction
        .query_row("SELECT count(*) FROM temp.commit_guard", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(deferred, 1);
    let invalid_table: String = transaction
        .query_row("PRAGMA temp.foreign_key_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(invalid_table, "commit_guard");
    assert_eq!(pending.commit(&host), Err("storage_commit_unknown"));
    assert!(matches!(store.state, State::Retired));
    assert!(store.usage == usage, "storage_unknown_commit_usage_changed");
    assert!(store.connection.as_ref().unwrap().is_autocommit());
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("storage_unavailable")
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(revision),
                RECOVERED,
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_unavailable")
    );
    assert_eq!(store.lock(), Err("storage_unavailable"));
    assert_eq!(
        store.unlock(fixture.key(), &host),
        Err("storage_unavailable")
    );
    assert!(matches!(store.state, State::Retired));
    store.close().unwrap();
    drop(store);

    // Reconcile the authenticated database before issuing a new CAS write;
    // neither the failed candidate nor the discarded owner is retried.
    let mut reopened = fixture.open(&host);
    expect_record(&mut reopened, &host, revision, ORIGINAL);
    assert!(reopened.usage == usage, "storage_reconciled_usage_changed");
    assert_eq!(
        write(&mut reopened, &host, Some(revision), RECOVERED),
        revision + 1
    );
    reopened.close().unwrap();
    drop(reopened);
    let mut confirmed = fixture.open(&host);
    expect_record(&mut confirmed, &host, revision + 1, RECOVERED);
    confirmed.close().unwrap();
    drop(confirmed);
}

#[test]
fn native_page_exhaustion_rolls_back_preparation_and_same_owner_recovers_after_capacity_returns() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let revision = write(&mut store, &host, None, ORIGINAL);
    let usage = store.usage;
    let connection = store.connection().unwrap();
    let checkpoint: (i64, i64, i64) = connection
        .query_row("PRAGMA main.wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    assert_eq!(checkpoint, (0, 0, 0));
    let original_limit: i64 = connection
        .pragma_query_value(Some("main"), "max_page_count", |row| row.get(0))
        .unwrap();
    let page_count: i64 = connection
        .pragma_query_value(Some("main"), "page_count", |row| row.get(0))
        .unwrap();
    let free_pages: i64 = connection
        .pragma_query_value(Some("main"), "freelist_count", |row| row.get(0))
        .unwrap();
    assert!(page_count > 0 && page_count < original_limit);
    assert_eq!(free_pages, 0);
    connection
        .pragma_update(Some("main"), "max_page_count", page_count)
        .unwrap();
    let applied_limit: i64 = connection
        .pragma_query_value(Some("main"), "max_page_count", |row| row.get(0))
        .unwrap();
    assert_eq!(applied_limit, page_count);

    let candidate = Zeroizing::new(vec![b'x'; MAX_RECORD_BYTES]);
    // First establish the actual engine failure and its automatic rollback
    // using a real encrypted connection, rather than injecting a Rust error.
    let transaction = store
        .connection
        .as_mut()
        .unwrap()
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(!transaction.is_autocommit());
    let native_error = transaction
        .execute(
            "UPDATE ekdys_records SET value=?1 WHERE record_id=?2",
            params![
                codec::encode(&candidate, Compression::Disabled)
                    .unwrap()
                    .as_slice(),
                RECORD
            ],
        )
        .expect_err("native page ceiling must reject the large candidate");
    assert!(
        matches!(native_error, rusqlite::Error::SqliteFailure(error, _) if error.code == ErrorCode::DiskFull),
        "storage_capacity_fixture_requires_sqlite_full"
    );
    assert!(
        transaction.is_autocommit(),
        "storage_capacity_fixture_requires_engine_automatic_rollback"
    );
    drop(transaction);

    // The public preparation encounters the same native shortage. Its cleanup
    // must recognize the completed engine rollback instead of retiring a valid
    // owner after issuing a second, invalid ROLLBACK.
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(revision),
                candidate.as_slice(),
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_write_failed")
    );
    assert!(matches!(store.state, State::Ready));
    assert!(store.connection.as_ref().unwrap().is_autocommit());
    assert!(store.usage == usage, "storage_failed_prepare_usage_changed");
    expect_record(&mut store, &host, revision, ORIGINAL);

    store
        .connection()
        .unwrap()
        .pragma_update(Some("main"), "max_page_count", original_limit)
        .unwrap();
    assert_eq!(
        write(&mut store, &host, Some(revision), candidate.as_slice()),
        revision + 1
    );
    expect_record(&mut store, &host, revision + 1, candidate.as_slice());
    store.close().unwrap();
    drop(store);
    let mut reopened = fixture.open(&host);
    expect_record(&mut reopened, &host, revision + 1, candidate.as_slice());
    reopened.close().unwrap();
    drop(reopened);
}
