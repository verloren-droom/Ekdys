//! Real target operations establish cancellation and post-admission outcomes.

use super::*;
use rusqlite::hooks::{Action, AuthAction, AuthContext, Authorization, TransactionOperation};
use std::{
    cell::Cell,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

fn incomplete(fixture: &Fixture, host: &Host) {
    assert_eq!(
        Store::open(
            &fixture.path("copy"),
            fixture.key(false),
            fixture.context.clone(),
            host
        )
        .err(),
        Some("storage_schema_failed")
    );
    assert_eq!(
        Store::create(
            &fixture.path("copy"),
            fixture.key(false),
            fixture.context.clone(),
            host
        )
        .err(),
        Some("storage_exists")
    );
}

fn recover(source: &mut Store, fixture: &Fixture, host: &Host) {
    expect_record(source, host, 1, ORIGINAL);
    assert_eq!(write(source, host, Some(1), UPDATED), 2);
    let expected = source.usage;
    let mut destination = source
        .begin_copy(
            host,
            &fixture.path("recovered"),
            fixture.key(false),
            &|| false,
        )
        .unwrap()
        .commit(host)
        .unwrap();
    expect_record(&mut destination, host, 2, UPDATED);
    expect_usage(&destination, expected);
    destination.close().unwrap();
    drop(destination);
    let fresh_host = authorized_host();
    let mut confirmed = fixture.open("recovered", &fresh_host);
    expect_record(&mut confirmed, &fresh_host, 2, UPDATED);
    expect_usage(&confirmed, expected);
    confirmed.close().unwrap();
    source.close().unwrap();
}

#[test]
fn maintenance_cancellation_does_not_hide_a_rejected_target_rollback_or_retire_a_healthy_source() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.create(&host);
    assert_eq!(write(&mut source, &host, None, ORIGINAL), 1);
    let cancelled = Cell::new(false);
    let observer = || cancelled.get();
    let mut pending = source
        .begin_copy(&host, &fixture.path("copy"), fixture.key(false), &observer)
        .unwrap();
    let rejected = RejectedTransactions::install(
        pending
            .destination
            .as_mut()
            .unwrap()
            .connection
            .as_mut()
            .unwrap(),
        false,
    );
    cancelled.set(true);
    assert_eq!(pending.commit(&host).err(), Some("storage_rollback_failed"));
    rejected.assert_attempts(0, 1);
    assert!(matches!(source.state, State::Ready));
    assert!(source.connection().unwrap().is_autocommit());
    incomplete(&fixture, &host);
    recover(&mut source, &fixture, &host);
}

#[test]
fn maintenance_cancellation_observed_inside_native_commit_preserves_committed_or_unknown_outcomes()
{
    for reject_commit in [false, true] {
        let fixture = Fixture::new();
        let host = authorized_host();
        let mut source = fixture.create(&host);
        assert_eq!(write(&mut source, &host, None, ORIGINAL), 1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let observer = || cancelled.load(Ordering::SeqCst);
        let mut pending = source
            .begin_copy(&host, &fixture.path("copy"), fixture.key(false), &observer)
            .unwrap();
        let signal = cancelled.clone();
        let commits = Arc::new(AtomicUsize::new(0));
        let attempts = commits.clone();
        pending
            .destination
            .as_mut()
            .unwrap()
            .connection
            .as_mut()
            .unwrap()
            .authorizer(Some(move |context: AuthContext<'_>| match context.action {
                AuthAction::Transaction {
                    operation: TransactionOperation::Unknown,
                } => {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    signal.store(true, Ordering::SeqCst);
                    if reject_commit {
                        Authorization::Deny
                    } else {
                        Authorization::Allow
                    }
                }
                _ => Authorization::Allow,
            }))
            .unwrap();
        let result = pending.commit(&host);
        assert!(cancelled.load(Ordering::SeqCst));
        assert_eq!(commits.load(Ordering::SeqCst), 1);
        if reject_commit {
            assert_eq!(result.err(), Some("storage_commit_unknown"));
            incomplete(&fixture, &host);
        } else {
            let mut committed = result.unwrap();
            expect_record(&mut committed, &host, 1, ORIGINAL);
            committed.close().unwrap();
            drop(committed);
            let fresh_host = authorized_host();
            let mut confirmed = fixture.open("copy", &fresh_host);
            expect_record(&mut confirmed, &fresh_host, 1, ORIGINAL);
            confirmed.close().unwrap();
        }
        assert!(matches!(source.state, State::Ready));
        recover(&mut source, &fixture, &host);
    }
}

#[test]
fn maintenance_cancellation_after_one_native_insert_stops_remaining_copy_work_and_recovers_completely()
 {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.create(&host);
    assert_eq!(write(&mut source, &host, None, ORIGINAL), 1);
    assert_eq!(
        source
            .begin_write(
                &host,
                "draft:second",
                None,
                CURRENT,
                crate::Compression::Disabled
            )
            .unwrap()
            .commit(&host)
            .unwrap(),
        2
    );
    let expected = source.usage;
    let cancelled = Arc::new(AtomicBool::new(false));
    let observer = || cancelled.load(Ordering::SeqCst);
    let mut pending = source
        .begin_copy(&host, &fixture.path("copy"), fixture.key(false), &observer)
        .unwrap();
    let destination = pending
        .destination
        .as_mut()
        .unwrap()
        .connection
        .as_mut()
        .unwrap();
    // Re-enter the same scan in its actual prepared target transaction, as the
    // native cleanup tests do. SQLite omits update hooks for WITHOUT ROWID
    // records; a memory-only TEMP trigger counts each actual inserted row.
    // No callback invocation count or elapsed threshold controls cancellation.
    let temp_store: i64 = destination
        .pragma_query_value(None, "temp_store", |row| row.get(0))
        .unwrap();
    assert_eq!(temp_store, 2);
    destination
        .execute_batch(
            "DELETE FROM ekdys_records;
        CREATE TEMP TABLE copy_progress(id INTEGER PRIMARY KEY);
        CREATE TEMP TRIGGER observe_copy AFTER INSERT ON main.ekdys_records BEGIN
            INSERT INTO copy_progress(id) VALUES(NULL);
        END;",
        )
        .unwrap();
    let inserts = Arc::new(AtomicUsize::new(0));
    let counted = inserts.clone();
    let signal = cancelled.clone();
    destination
        .update_hook(Some(
            move |action: Action, database: &str, table: &str, _row: i64| {
                if action == Action::SQLITE_INSERT && database == "temp" && table == "copy_progress"
                {
                    counted.fetch_add(1, Ordering::SeqCst);
                    signal.store(true, Ordering::SeqCst);
                }
            },
        ))
        .unwrap();
    let connection = pending.source.connection.as_mut().unwrap();
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let started = Instant::now();
    let result = copy_records(
        &transaction,
        destination,
        &pending.source.context,
        expected,
        &host,
        pending.tickets.as_ref().unwrap(),
        &mut pending.source.state,
    );
    let elapsed = started.elapsed();
    assert_eq!(result, Err("storage_cancelled"));
    assert_eq!(inserts.load(Ordering::SeqCst), 1);
    assert!(inserts.load(Ordering::SeqCst) < expected.records as usize);
    let inserted: i64 = destination
        .query_row("SELECT count(*) FROM copy_progress", [], |row| row.get(0))
        .unwrap();
    assert_eq!(inserted, 1);
    rollback(transaction, &mut pending.source.state).unwrap();
    pending.cancel().unwrap();
    assert!(matches!(source.state, State::Ready));
    expect_usage(&source, expected);
    incomplete(&fixture, &host);
    println!(
        "\nstorage_cancel_work source_records={} inserted_records=1 elapsed_us={}",
        expected.records,
        elapsed.as_micros()
    );
    recover(&mut source, &fixture, &host);
}
