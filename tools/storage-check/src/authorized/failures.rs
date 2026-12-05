//! Real SQLCipher transaction failures, with no public connection escape hatch.
mod wal_journey;

use super::{Store, record_revision};
use crate::{
    MARKER, MAX_RECORD_BYTES, Result, STORAGE_PLUGIN,
    authorization_journey::{close_result, decide, expect_value, fresh_host},
    output_engine,
};
use ekdys_core::{Capability, Consent, Host};
use std::path::Path;
use zeroize::Zeroizing;

fn check(condition: bool) -> Result<()> {
    if !condition {
        return Err("storage_failure_check_failed");
    }
    Ok(())
}

fn rejected<T>(result: Result<T>, expected: &str) -> Result<()> {
    check(matches!(result, Err(error) if error == expected))
}

fn approved_host() -> Result<Host> {
    let mut host = fresh_host()?;
    decide(&mut host, Capability::StorageRead, Consent::Allow)?;
    decide(&mut host, Capability::StorageWrite, Consent::Allow)?;
    Ok(host)
}

fn unavailable(store: &mut Store, host: &Host) -> Result<()> {
    rejected(store.begin_read(host), "storage_unavailable")?;
    rejected(
        store.begin_write(host, MARKER.as_bytes()),
        "storage_unavailable",
    )
}

fn commit_failure(store: &mut Store, host: &Host) -> Result<()> {
    expect_value(store, host, MARKER.as_bytes())?;
    // TEMP objects belong only to this connection. The missing parent is a
    // genuine deferred constraint: UPDATE succeeds and COMMIT must fail.
    store
        .connection
        .execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TEMP TABLE failure_parent(id INTEGER PRIMARY KEY);
             CREATE TEMP TABLE failure_child(parent INTEGER REFERENCES failure_parent(id)
                 DEFERRABLE INITIALLY DEFERRED);",
        )
        .map_err(|_| "storage_failure_setup_failed")?;
    let foreign_keys: i64 = store
        .connection
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .map_err(|_| "storage_failure_setup_failed")?;
    check(foreign_keys == 1)?;
    let pending = store.begin_write(host, MARKER.as_bytes())?;
    let transaction = pending
        .transaction
        .as_ref()
        .ok_or("storage_failure_setup_failed")?;
    transaction
        .execute("INSERT INTO temp.failure_child VALUES(1)", [])
        .map_err(|_| "storage_failure_setup_failed")?;
    let violations: i64 = transaction
        .query_row(
            "SELECT count(*) FROM pragma_foreign_key_check('failure_child', 'temp')",
            [],
            |row| row.get(0),
        )
        .map_err(|_| "storage_failure_setup_failed")?;
    check(violations == 1)?;
    rejected(pending.commit(host), "storage_commit_unknown")?;
    unavailable(store, host)
}

fn capacity_failure(store: &mut Store, host: &Host) -> Result<i64> {
    expect_value(store, host, MARKER.as_bytes())?;
    let previous = record_revision(&store.connection)?;
    let original_maximum: i64 = store
        .connection
        .pragma_query_value(None, "max_page_count", |row| row.get(0))
        .map_err(|_| "storage_failure_setup_failed")?;
    let pages: i64 = store
        .connection
        .pragma_query_value(None, "page_count", |row| row.get(0))
        .map_err(|_| "storage_failure_setup_failed")?;
    check(pages > 0 && pages < 8)?;
    let maximum: i64 = store
        .connection
        .query_row(&format!("PRAGMA max_page_count={pages}"), [], |row| {
            row.get(0)
        })
        .map_err(|_| "storage_failure_setup_failed")?;
    check(maximum == pages)?;
    let oversized_for_file = Zeroizing::new(vec![0xa7; MAX_RECORD_BYTES]);
    // SQLITE_FULL automatically rolls back the transaction. That known clean
    // state must not be misreported as a failure of an unnecessary ROLLBACK.
    rejected(
        store.begin_write(host, oversized_for_file.as_slice()),
        "storage_write_failed",
    )?;
    check(store.connection.is_autocommit())?;
    expect_value(store, host, MARKER.as_bytes())?;
    check(record_revision(&store.connection)? == previous)?;

    let restored_limit: i64 = store
        .connection
        .query_row(
            &format!("PRAGMA max_page_count={original_maximum}"),
            [],
            |row| row.get(0),
        )
        .map_err(|_| "storage_failure_setup_failed")?;
    check(restored_limit == original_maximum)?;
    let committed = store
        .begin_write(host, oversized_for_file.as_slice())?
        .commit(host)?;
    check(Some(committed) == (previous as u64).checked_add(1))?;
    expect_value(store, host, oversized_for_file.as_slice())?;
    let restored = store.begin_write(host, MARKER.as_bytes())?.commit(host)?;
    check(Some(restored) == committed.checked_add(1))?;
    expect_value(store, host, MARKER.as_bytes())?;
    record_revision(&store.connection)
}

fn reopen_and_write(path: &Path, key: &[u8; 32], store_id: &[u8; 16], previous: i64) -> Result<()> {
    let mut host = fresh_host()?;
    let mut store = Store::open(path, key, store_id, &host, STORAGE_PLUGIN)?;
    let result = (|| {
        rejected(store.begin_read(&host), "permission_denied")?;
        decide(&mut host, Capability::StorageRead, Consent::Allow)?;
        decide(&mut host, Capability::StorageWrite, Consent::Allow)?;
        expect_value(&mut store, &host, MARKER.as_bytes())?;
        check(record_revision(&store.connection)? == previous)?;
        let committed = store.begin_write(&host, MARKER.as_bytes())?.commit(&host)?;
        check(Some(committed) == (previous as u64).checked_add(1))?;
        expect_value(&mut store, &host, MARKER.as_bytes())
    })();
    close_result(store, result)
}

pub(crate) fn run(path: &Path, key: &[u8; 32], store_id: &[u8; 16]) -> Result<()> {
    let host = approved_host()?;
    let mut store = Store::open(path, key, store_id, &host, STORAGE_PLUGIN)?;
    let initial = match record_revision(&store.connection) {
        Ok(revision) => revision,
        Err(error) => return close_result(store, Err(error)),
    };
    let engine = store.engine().clone();
    let result = commit_failure(&mut store, &host);
    close_result(store, result)?;
    reopen_and_write(path, key, store_id, initial)?;

    let host = approved_host()?;
    let mut store = Store::open(path, key, store_id, &host, STORAGE_PLUGIN)?;
    let result = capacity_failure(&mut store, &host);
    let committed = match result {
        Ok(revision) => {
            close_result(store, Ok(()))?;
            revision
        }
        Err(error) => return close_result(store, Err(error)),
    };
    reopen_and_write(path, key, store_id, committed)?;
    wal_journey::run(path, key, store_id)?;
    output_engine(engine, "failures_verified")
}
