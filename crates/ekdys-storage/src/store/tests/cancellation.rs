//! Cooperative cancellation through real encrypted transactions. Native hooks
//! only signal an external caller or reject a real cleanup instruction.

use super::*;
use std::{cell::Cell, sync::atomic::AtomicBool};

const SECOND_RECORD: &str = "draft:second";
const SECOND_VALUE: &[u8] = b"EKDYS_SYNTHETIC_SECOND_CANCELLATION_DRAFT";

struct Destination {
    path: PathBuf,
    sealed: SealedKey,
}

impl Destination {
    fn new(fixture: &Fixture, name: &str) -> Self {
        let directory = fixture.directory.join(name);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        Self {
            path: directory.join("records.db"),
            sealed: SealedKey::generate(
                Zeroizing::new(*fixture.wrapping_root),
                &fixture.context,
                KEY_EPOCH + 1,
            )
            .unwrap(),
        }
    }

    fn key(&self, fixture: &Fixture) -> DataKey {
        SealedKey::open(
            self.sealed.as_bytes(),
            &self.sealed.hash(),
            Zeroizing::new(*fixture.wrapping_root),
            &fixture.context,
            KEY_EPOCH + 1,
        )
        .unwrap()
    }

    fn open(&self, fixture: &Fixture, host: &Host) -> crate::Result<Store> {
        Store::open(&self.path, self.key(fixture), fixture.context.clone(), host)
    }
}

fn source(fixture: &Fixture, host: &Host, populated: bool) -> Store {
    let mut source = fixture.create(host);
    if populated {
        assert_eq!(write(&mut source, host, None, ORIGINAL), 1);
        assert_eq!(
            source
                .begin_write(
                    host,
                    SECOND_RECORD,
                    None,
                    SECOND_VALUE,
                    crate::Compression::Disabled
                )
                .unwrap()
                .commit(host)
                .unwrap(),
            2
        );
    }
    source
}

fn expect_snapshot(store: &mut Store, host: &Host, populated: bool, revision: u64, value: &[u8]) {
    if populated {
        expect_record(store, host, revision, value);
        let second = store
            .begin_read(host, SECOND_RECORD)
            .unwrap()
            .finish(host)
            .unwrap()
            .unwrap();
        assert_eq!(second.revision, 2);
        assert!(
            second.value.as_slice() == SECOND_VALUE,
            "cancellation_second_record_mismatch"
        );
        assert_eq!(store.usage.records, 2);
        assert_eq!(store.usage.bytes, (value.len() + SECOND_VALUE.len()) as i64);
    } else {
        assert!(
            store
                .begin_read(host, RECORD)
                .unwrap()
                .finish(host)
                .unwrap()
                .is_none()
        );
        assert_eq!(store.usage.records, 0);
        assert_eq!(store.usage.bytes, 0);
    }
}

fn copy(source: &mut Store, host: &Host, destination: &Destination, fixture: &Fixture) {
    let mut copied = source
        .begin_copy(host, &destination.path, destination.key(fixture), &|| false)
        .unwrap()
        .commit(host)
        .unwrap();
    copied.close().unwrap();
}

fn recover(source: &mut Store, host: &Host, fixture: &Fixture, populated: bool) {
    let revision = if populated {
        assert_eq!(write(source, host, Some(1), RECOVERED), 2);
        2
    } else {
        assert_eq!(write(source, host, None, RECOVERED), 1);
        1
    };
    let destination = Destination::new(fixture, "recovered");
    copy(source, host, &destination, fixture);
    source
        .begin_handoff(host, &destination.path, destination.key(fixture), &|| false)
        .unwrap()
        .commit(host)
        .unwrap();
    assert!(matches!(source.state, State::Retired));
    assert!(source.connection.is_none());
    let fresh_host = authorized_host();
    let mut confirmed = destination.open(fixture, &fresh_host).unwrap();
    expect_record(&mut confirmed, &fresh_host, revision, RECOVERED);
    assert_eq!(
        write(&mut confirmed, &fresh_host, Some(revision), CANDIDATE),
        revision + 1
    );
    confirmed.close().unwrap();
}

fn expect_incomplete(destination: &Destination, fixture: &Fixture, host: &Host) {
    assert!(destination.path.is_file());
    assert_eq!(
        destination.open(fixture, host).err(),
        Some("storage_schema_failed")
    );
    assert_eq!(
        Store::create(
            &destination.path,
            destination.key(fixture),
            fixture.context.clone(),
            host
        )
        .err(),
        Some("storage_exists")
    );
}

#[test]
fn maintenance_cancellation_before_admission_and_after_preparation_preserves_empty_and_populated_sources()
 {
    for handoff in [false, true] {
        for populated in [false, true] {
            let fixture = Fixture::new();
            let host = authorized_host();
            let mut source = source(&fixture, &host, populated);
            let expected = source.usage;
            let destination = Destination::new(&fixture, "candidate");
            if handoff {
                copy(&mut source, &host, &destination, &fixture);
            }
            let before = destination
                .path
                .exists()
                .then(|| fs::read(&destination.path).unwrap());
            let result = if handoff {
                source
                    .begin_handoff(&host, &destination.path, destination.key(&fixture), &|| {
                        true
                    })
                    .err()
            } else {
                source
                    .begin_copy(&host, &destination.path, destination.key(&fixture), &|| {
                        true
                    })
                    .err()
            };
            assert_eq!(result, Some("storage_cancelled"));
            assert_eq!(
                destination
                    .path
                    .exists()
                    .then(|| fs::read(&destination.path).unwrap()),
                before
            );
            assert!(source.usage == expected);
            expect_snapshot(&mut source, &host, populated, 1, ORIGINAL);

            let cancelled = Cell::new(false);
            let observer = || cancelled.get();
            if handoff {
                let pending = source
                    .begin_handoff(
                        &host,
                        &destination.path,
                        destination.key(&fixture),
                        &observer,
                    )
                    .unwrap();
                cancelled.set(true);
                assert_eq!(pending.commit(&host), Err("storage_cancelled"));
                let mut target = destination.open(&fixture, &host).unwrap();
                expect_snapshot(&mut target, &host, populated, 1, ORIGINAL);
                target.close().unwrap();
            } else {
                let pending = source
                    .begin_copy(
                        &host,
                        &destination.path,
                        destination.key(&fixture),
                        &observer,
                    )
                    .unwrap();
                cancelled.set(true);
                assert_eq!(pending.commit(&host).err(), Some("storage_cancelled"));
                expect_incomplete(&destination, &fixture, &host);
            }
            assert!(matches!(source.state, State::Ready));
            assert!(source.connection().unwrap().is_autocommit());
            assert!(source.usage == expected);
            expect_snapshot(&mut source, &host, populated, 1, ORIGINAL);
            recover(&mut source, &host, &fixture, populated);
        }
    }
}

struct ScanCancellation {
    cancelled: Arc<AtomicBool>,
    armed: Arc<AtomicBool>,
    native_steps: Arc<AtomicUsize>,
    rollbacks: Arc<AtomicUsize>,
}

#[test]
fn maintenance_cancellation_at_snapshot_end_prevents_returning_empty_or_populated_candidates() {
    for handoff in [false, true] {
        for populated in [false, true] {
            let fixture = Fixture::new();
            let host = authorized_host();
            let mut source = source(&fixture, &host, populated);
            let expected = source.usage;
            let destination = Destination::new(&fixture, "candidate");
            if handoff {
                copy(&mut source, &host, &destination, &fixture);
            }
            let cancelled = Arc::new(AtomicBool::new(false));
            let signal = cancelled.clone();
            let rollbacks = Arc::new(AtomicUsize::new(0));
            let attempts = rollbacks.clone();
            source
                .connection
                .as_mut()
                .unwrap()
                .authorizer(Some(move |context: AuthContext<'_>| {
                    if matches!(
                        context.action,
                        AuthAction::Transaction {
                            operation: TransactionOperation::Rollback
                        }
                    ) {
                        attempts.fetch_add(1, Ordering::SeqCst);
                        signal.store(true, Ordering::SeqCst);
                    }
                    Authorization::Allow
                }))
                .unwrap();
            let observer = || cancelled.load(Ordering::SeqCst);
            let error = if handoff {
                source
                    .begin_handoff(
                        &host,
                        &destination.path,
                        destination.key(&fixture),
                        &observer,
                    )
                    .err()
            } else {
                source
                    .begin_copy(
                        &host,
                        &destination.path,
                        destination.key(&fixture),
                        &observer,
                    )
                    .err()
            };
            assert_eq!(error, Some("storage_cancelled"));
            assert!(cancelled.load(Ordering::SeqCst));
            assert_eq!(rollbacks.load(Ordering::SeqCst), 1);
            assert!(source.usage == expected);
            assert!(matches!(source.state, State::Ready));
            assert!(source.connection().unwrap().is_autocommit());
            RejectedTransactions::remove(source.connection.as_mut().unwrap());
            expect_snapshot(&mut source, &host, populated, 1, ORIGINAL);
            if handoff {
                let mut target = destination.open(&fixture, &host).unwrap();
                expect_snapshot(&mut target, &host, populated, 1, ORIGINAL);
                target.close().unwrap();
            } else {
                expect_incomplete(&destination, &fixture, &host);
            }
            recover(&mut source, &host, &fixture, populated);
        }
    }
}

impl ScanCancellation {
    fn install(connection: &mut Connection, reject_rollback: bool) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let armed = Arc::new(AtomicBool::new(false));
        let native_steps = Arc::new(AtomicUsize::new(0));
        let rollbacks = Arc::new(AtomicUsize::new(0));
        let observed_scan = armed.clone();
        let observed_rollbacks = rollbacks.clone();
        connection
            .authorizer(Some(move |context: AuthContext<'_>| match context.action {
                AuthAction::Read {
                    table_name: "ekdys_records",
                    column_name: "value",
                } => {
                    observed_scan.store(true, Ordering::SeqCst);
                    Authorization::Allow
                }
                AuthAction::Transaction {
                    operation: TransactionOperation::Rollback,
                } => {
                    observed_rollbacks.fetch_add(1, Ordering::SeqCst);
                    if reject_rollback {
                        Authorization::Deny
                    } else {
                        Authorization::Allow
                    }
                }
                _ => Authorization::Allow,
            }))
            .unwrap();
        let active_scan = armed.clone();
        let active_steps = native_steps.clone();
        let signal = cancelled.clone();
        connection
            .progress_handler(
                1,
                Some(move || {
                    if active_scan.load(Ordering::SeqCst) {
                        active_steps.fetch_add(1, Ordering::SeqCst);
                        signal.store(true, Ordering::SeqCst);
                    }
                    false // SQLite continues; only the product observer cancels work.
                }),
            )
            .unwrap();
        Self {
            cancelled,
            armed,
            native_steps,
            rollbacks,
        }
    }

    fn remove(connection: &mut Connection) {
        connection
            .progress_handler(0, None::<fn() -> bool>)
            .unwrap();
        RejectedTransactions::remove(connection);
    }
}

#[test]
fn maintenance_cancellation_during_native_scans_reports_single_cleanup_and_recovers_with_a_new_owner()
 {
    for handoff in [false, true] {
        for reject_rollback in [false, true] {
            let fixture = Fixture::new();
            let host = authorized_host();
            let mut source = source(&fixture, &host, true);
            let expected = source.usage;
            let destination = Destination::new(&fixture, "candidate");
            if handoff {
                copy(&mut source, &host, &destination, &fixture);
            }
            let signal =
                ScanCancellation::install(source.connection.as_mut().unwrap(), reject_rollback);
            let admitted_scan_boundary = Cell::new(false);
            let observer = || {
                if !signal.cancelled.load(Ordering::SeqCst) {
                    return false;
                }
                // SQLite may run progress callbacks while preparing SELECT.
                // For handoff, admit the first signalled boundary so a source
                // rows.next executes before the next cooperative stop. The
                // progress count alone never claims a number of rows read.
                !handoff || admitted_scan_boundary.replace(true)
            };
            let error = if handoff {
                source
                    .begin_handoff(
                        &host,
                        &destination.path,
                        destination.key(&fixture),
                        &observer,
                    )
                    .err()
            } else {
                source
                    .begin_copy(
                        &host,
                        &destination.path,
                        destination.key(&fixture),
                        &observer,
                    )
                    .err()
            };
            assert_eq!(
                error,
                Some(if reject_rollback {
                    "storage_source_rollback_failed"
                } else {
                    "storage_cancelled"
                })
            );
            assert!(signal.armed.load(Ordering::SeqCst));
            assert!(signal.native_steps.load(Ordering::SeqCst) > 0);
            assert!(signal.cancelled.load(Ordering::SeqCst));
            assert!(!handoff || admitted_scan_boundary.get());
            assert_eq!(signal.rollbacks.load(Ordering::SeqCst), 1);
            assert!(source.usage == expected);
            if reject_rollback {
                assert!(matches!(source.state, State::Retired));
                assert!(!source.connection.as_ref().unwrap().is_autocommit());
                assert_eq!(
                    source.begin_read(&host, RECORD).err(),
                    Some("storage_unavailable")
                );
            } else {
                assert!(matches!(source.state, State::Ready));
                assert!(source.connection().unwrap().is_autocommit());
            }
            ScanCancellation::remove(source.connection.as_mut().unwrap());
            source.close().unwrap();
            drop(source);
            let fresh_host = authorized_host();
            let mut recovered = fixture.open(&fresh_host);
            expect_snapshot(&mut recovered, &fresh_host, true, 1, ORIGINAL);
            if handoff {
                let mut target = destination.open(&fixture, &fresh_host).unwrap();
                expect_snapshot(&mut target, &fresh_host, true, 1, ORIGINAL);
                target.close().unwrap();
            } else {
                expect_incomplete(&destination, &fixture, &fresh_host);
            }
            recover(&mut recovered, &fresh_host, &fixture, true);
        }
    }
}

#[test]
fn copy_observer_unwinding_retires_the_source_until_explicit_close_and_authorized_recovery() {
    for reject_rollback in [false, true] {
        let fixture = Fixture::new();
        let host = authorized_host();
        let mut source = source(&fixture, &host, true);
        let expected = source.usage;
        let destination = Destination::new(&fixture, "candidate");
        let signal =
            ScanCancellation::install(source.connection.as_mut().unwrap(), reject_rollback);
        let observer = || {
            assert!(
                !signal.cancelled.load(Ordering::SeqCst),
                "synthetic copy observer failed during native read preparation"
            );
            false
        };
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = source.begin_copy(
                &host,
                &destination.path,
                destination.key(&fixture),
                &observer,
            );
        }));
        assert!(panicked.is_err(), "copy observer did not unwind");
        assert!(signal.armed.load(Ordering::SeqCst));
        assert!(signal.native_steps.load(Ordering::SeqCst) > 0);
        assert_eq!(signal.rollbacks.load(Ordering::SeqCst), 1);
        assert_eq!(
            source.connection.as_ref().unwrap().is_autocommit(),
            !reject_rollback
        );
        assert!(source.usage == expected);
        assert!(matches!(source.state, State::Retired));
        assert_eq!(
            source.begin_read(&host, RECORD).err(),
            Some("storage_unavailable")
        );
        assert_eq!(
            source
                .begin_write(
                    &host,
                    RECORD,
                    Some(1),
                    CANDIDATE,
                    crate::Compression::Disabled,
                )
                .err(),
            Some("storage_unavailable")
        );
        assert_eq!(source.lock(), Err("storage_unavailable"));
        assert_eq!(
            source.unlock(fixture.key(), &host),
            Err("storage_unavailable")
        );
        assert_eq!(
            Store::open(
                &fixture.directory.join("records.db"),
                fixture.key(),
                fixture.context.clone(),
                &host,
            )
            .err(),
            Some("storage_busy")
        );
        expect_incomplete(&destination, &fixture, &host);
        // Neither rejected access nor target inspection retries a failed source
        // rollback. Fault removal permits cleanup, never reuse of this owner.
        assert_eq!(signal.rollbacks.load(Ordering::SeqCst), 1);
        ScanCancellation::remove(source.connection.as_mut().unwrap());
        source.close().unwrap();
        assert_eq!(signal.rollbacks.load(Ordering::SeqCst), 1);
        assert_eq!(
            Store::open(
                &fixture.directory.join("records.db"),
                fixture.key(),
                fixture.context.clone(),
                &host,
            )
            .err(),
            Some("storage_busy")
        );
        drop(source);

        let fresh_host = authorized_host();
        let mut recovered = fixture.open(&fresh_host);
        assert!(recovered.usage == expected);
        expect_snapshot(&mut recovered, &fresh_host, true, 1, ORIGINAL);
        recover(&mut recovered, &fresh_host, &fixture, true);
    }
}
