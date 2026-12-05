//! Reused writes, a pinned reader, explicit maintenance refusal and recovery.
use super::{approved_host, check, rejected, reopen_and_write, unavailable};
use crate::{
    MARKER, MAX_RECORD_BYTES, Result, STORAGE_PLUGIN,
    authorization_journey::{close_result, expect_value},
    authorized::{Store, WAL_CHECKPOINT_FRAMES, record_revision},
    close, open,
};
use rusqlite::Connection;
use std::path::Path;
use zeroize::Zeroizing;

fn frames(connection: &Connection) -> Result<i64> {
    let (busy, frames, checkpointed): (i64, i64, i64) = connection
        .query_row("PRAGMA main.wal_checkpoint(NOOP)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(|_| "storage_failure_check_failed")?;
    check(busy == 0 && frames >= 0 && checkpointed >= 0 && checkpointed <= frames)?;
    Ok(frames)
}

fn fill_log(store: &mut Store, host: &ekdys_core::Host) -> Result<()> {
    // A fixed loop budget exposes a failure to accumulate; never wait forever.
    for _ in 0..WAL_CHECKPOINT_FRAMES {
        if frames(&store.connection)? >= WAL_CHECKPOINT_FRAMES {
            return Ok(());
        }
        let previous = record_revision(&store.connection)?;
        let revision = store.begin_write(host, MARKER.as_bytes())?.commit(host)?;
        check(Some(revision) == (previous as u64).checked_add(1))?;
    }
    check(frames(&store.connection)? >= WAL_CHECKPOINT_FRAMES)
}

fn invalid_journal(path: &Path, key: &[u8; 32], store_id: &[u8; 16]) -> Result<()> {
    let host = approved_host()?;
    let mut store = Store::open(path, key, store_id, &host, STORAGE_PLUGIN)?;
    let exercised = (|| {
        let previous = record_revision(&store.connection)?;
        let journal: String = store
            .connection
            .query_row("PRAGMA main.journal_mode=DELETE", [], |row| row.get(0))
            .map_err(|_| "storage_failure_setup_failed")?;
        check(journal == "delete")?;
        rejected(store.begin_write(&host, b""), "storage_checkpoint_failed")?;
        unavailable(&mut store, &host)?;
        check(record_revision(&store.connection)? == previous)?;
        Ok(previous)
    })();
    let revision = match exercised {
        Ok(revision) => {
            close_result(store, Ok(()))?;
            revision
        }
        Err(error) => return close_result(store, Err(error)),
    };
    reopen_and_write(path, key, store_id, revision)
}

pub(super) fn run(path: &Path, key: &[u8; 32], store_id: &[u8; 16]) -> Result<()> {
    let host = approved_host()?;
    let mut store = Store::open(path, key, store_id, &host, STORAGE_PLUGIN)?;
    let exercised = (|| {
        // Two complete cycles ensure connection reuse does not accumulate logs.
        for _ in 0..2 {
            fill_log(&mut store, &host)?;
            let previous = record_revision(&store.connection)?;
            let revision = store.begin_write(&host, MARKER.as_bytes())?.commit(&host)?;
            check(Some(revision) == (previous as u64).checked_add(1))?;
            check(frames(&store.connection)? < WAL_CHECKPOINT_FRAMES)?;
            expect_value(&mut store, &host, MARKER.as_bytes())?;
        }

        let (reader, _) = open(path, key)?;
        let blocked = (|| {
            reader
                .execute_batch("BEGIN")
                .map_err(|_| "storage_failure_setup_failed")?;
            let snapshot = record_revision(&reader)?;
            fill_log(&mut store, &host)?;
            let previous = record_revision(&store.connection)?;
            check(previous > snapshot && record_revision(&reader)? == snapshot)?;
            let candidate = Zeroizing::new(vec![0xa7; MAX_RECORD_BYTES]);
            rejected(
                store.begin_write(&host, candidate.as_slice()),
                "storage_checkpoint_busy",
            )?;
            check(store.connection.is_autocommit())?;
            check(record_revision(&store.connection)? == previous)?;
            expect_value(&mut store, &host, MARKER.as_bytes())?;

            reader
                .execute_batch("ROLLBACK")
                .map_err(|_| "storage_failure_setup_failed")?;
            let revision = store
                .begin_write(&host, candidate.as_slice())?
                .commit(&host)?;
            check(Some(revision) == (previous as u64).checked_add(1))?;
            check(frames(&store.connection)? < WAL_CHECKPOINT_FRAMES)?;
            expect_value(&mut store, &host, candidate.as_slice())?;
            let restored = store.begin_write(&host, MARKER.as_bytes())?.commit(&host)?;
            check(Some(restored) == revision.checked_add(1))?;
            expect_value(&mut store, &host, MARKER.as_bytes())
        })();
        close(reader)?;
        blocked?;
        record_revision(&store.connection)
    })();
    let revision = match exercised {
        Ok(revision) => {
            close_result(store, Ok(()))?;
            revision
        }
        Err(error) => return close_result(store, Err(error)),
    };
    reopen_and_write(path, key, store_id, revision)?;
    invalid_journal(path, key, store_id)
}
