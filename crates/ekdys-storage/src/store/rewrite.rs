//! Bounded maintenance of the current encrypted namespace under its original Host.

use super::{
    State, Store, Usage, candidate::StorageTickets, commit, decode_record, read_record, rollback,
    update_usage, validate_context, verify_location, wrong_host,
};
use crate::{Compression, MAX_RECORD_BYTES, Record, Result, valid_identifier};
use ekdys_core::Host;
use ekdys_protection::codec;
use rusqlite::{Connection, TransactionBehavior, params};
use std::cell::Cell;
use zeroize::Zeroizing;

pub enum RecordEdit {
    Keep,
    Delete,
    Replace(Zeroizing<Vec<u8>>),
}

/// Borrowed view of the authenticated snapshot. The policy may read a related
/// public record, but cannot select additional write destinations.
pub struct RecordLookup<'a> {
    connection: &'a Connection,
    revision: i64,
    faulted: Cell<bool>,
}

impl RecordLookup<'_> {
    pub fn read(&self, id: &str) -> Result<Option<Record>> {
        if !valid_identifier(id) {
            return Err("storage_invalid_input");
        }
        let result = read_record(self.connection, id, self.revision);
        if result.is_err() {
            self.faulted.set(true);
        }
        result
    }
}

struct Change {
    id: String,
    revision: u64,
    value: Option<Zeroizing<Vec<u8>>>,
}

#[must_use = "commit or cancel the prepared record rewrite"]
pub struct PendingRecordRewrite<'a> {
    store: &'a mut Store,
    tickets: StorageTickets<'a>,
    changes: Vec<Change>,
    next: Usage,
}

impl Store {
    /// The policy calculation occurs under a read snapshot. Returning the
    /// candidate ends that transaction while retaining exclusive Store access.
    pub fn prepare_record_rewrite<'a>(
        &'a mut self,
        host: &Host,
        cancelled: &'a dyn Fn() -> bool,
        mut plan: impl FnMut(&str, &Record, &RecordLookup<'_>) -> Result<RecordEdit>,
    ) -> Result<PendingRecordRewrite<'a>> {
        let tickets = StorageTickets::begin(self, host, cancelled)?;
        tickets.check_cancelled()?;
        verify_location(&self.location, &mut self.state)?;
        let usage = self.usage;
        let connection = self.connection.as_mut().ok_or("storage_unavailable")?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(|_| "storage_record_failed")?;

        // A panic in trusted policy code cannot leave a reusable owner after
        // rusqlite's best-effort rollback.
        self.state = State::Retired;
        let mut state = State::Ready;
        let prepared = prepare(
            &transaction,
            &self.context,
            usage,
            &tickets,
            host,
            &mut plan,
        );
        if matches!(
            prepared,
            Err("storage_context_failed" | "storage_record_failed")
        ) {
            state = State::Retired;
        }
        let cleanup = rollback(transaction, &mut state);
        self.state = state;
        cleanup?;
        let (changes, next) = prepared?;
        verify_location(&self.location, &mut self.state)?;
        tickets.validate(host, &self.context)?;
        Ok(PendingRecordRewrite {
            store: self,
            tickets,
            changes,
            next,
        })
    }
}

fn prepare(
    connection: &Connection,
    context: &crate::Context,
    usage: Usage,
    tickets: &StorageTickets<'_>,
    host: &Host,
    plan: &mut impl FnMut(&str, &Record, &RecordLookup<'_>) -> Result<RecordEdit>,
) -> Result<(Vec<Change>, Usage)> {
    if validate_context(connection, context)? != usage {
        return Err("storage_revision_conflict");
    }
    let lookup = RecordLookup {
        connection,
        revision: usage.revision,
        faulted: Cell::new(false),
    };
    let mut scan = connection
        .prepare("SELECT revision,value,record_id FROM ekdys_records ORDER BY record_id")
        .map_err(|_| "storage_record_failed")?;
    let mut rows = scan.query([]).map_err(|_| "storage_record_failed")?;
    let mut changes = Vec::new();
    let mut seen = 0;
    let mut seen_bytes = 0;
    let mut staged_bytes = 0;
    let mut next = usage;
    while let Some(row) = rows.next().map_err(|_| "storage_record_failed")? {
        tickets.validate(host, context)?;
        let id = row
            .get_ref(2)
            .map_err(|_| "storage_record_failed")?
            .as_str()
            .map_err(|_| "storage_record_failed")?;
        if id.starts_with('!') {
            return Err("storage_event_history_retained");
        }
        if !valid_identifier(id) || seen == usage.records {
            return Err("storage_record_failed");
        }
        let record = decode_record(row, usage.revision)
            .map_err(|_| "storage_record_failed")?
            .ok_or("storage_record_failed")?;
        seen += 1;
        seen_bytes += record.value.len() as i64;
        if seen_bytes > usage.bytes {
            return Err("storage_record_failed");
        }
        let decision = plan(id, &record, &lookup);
        if lookup.faulted.get() {
            return Err("storage_record_failed");
        }
        let value = match decision? {
            RecordEdit::Keep => continue,
            RecordEdit::Delete => {
                next.records -= 1;
                next.bytes -= record.value.len() as i64;
                None
            }
            RecordEdit::Replace(value) => {
                if value.len() > MAX_RECORD_BYTES {
                    return Err("storage_invalid_input");
                }
                if value.as_slice() == record.value.as_slice() {
                    continue;
                }
                if record.revision == i64::MAX as u64 {
                    return Err("storage_revision_exhausted");
                }
                staged_bytes += value.len() as u64;
                if staged_bytes > context.limits.max_bytes {
                    return Err("storage_quota_exceeded");
                }
                next.bytes += value.len() as i64 - record.value.len() as i64;
                Some(value)
            }
        };
        changes.push(Change {
            id: id.into(),
            revision: record.revision,
            value,
        });
    }
    if (seen, seen_bytes) != (usage.records, usage.bytes) {
        return Err("storage_record_failed");
    }
    if next.bytes > context.limits.max_bytes as i64 {
        return Err("storage_quota_exceeded");
    }
    if !changes.is_empty() {
        next.revision = next
            .revision
            .checked_add(1)
            .ok_or("storage_revision_exhausted")?;
    }
    Ok((changes, next))
}

impl PendingRecordRewrite<'_> {
    /// Abandon a candidate whose read transaction has already ended.
    pub fn cancel(self) {}

    pub fn commit(self, host: &Host, check: impl FnOnce() -> Result<()>) -> Result<()> {
        let Self {
            store,
            tickets,
            changes,
            next,
        } = self;
        wrong_host(host, store.host)?;
        tickets.validate(host, &store.context)?;
        verify_location(&store.location, &mut store.state)?;
        if changes.is_empty() {
            if validate_context(store.connection()?, &store.context)? != store.usage {
                return Err("storage_revision_conflict");
            }
            check()?;
            tickets.finish(host, &store.context)?;
            return verify_location(&store.location, &mut store.state);
        }
        store.maintain_wal()?;
        let transaction = store
            .connection
            .as_mut()
            .ok_or("storage_unavailable")?
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "storage_write_failed")?;
        let mut state = store.state;
        store.state = State::Retired;
        let prepared = (|| {
            if validate_context(&transaction, &store.context)? != store.usage {
                return Err("storage_revision_conflict");
            }
            apply_changes(&transaction, changes, &tickets)?;
            update_usage(&transaction, store.usage, next)?;
            check()?;
            verify_location(&store.location, &mut state)?;
            tickets.finish(host, &store.context)
        })();
        if let Err(error) = prepared {
            let cleanup = rollback(transaction, &mut state);
            store.state = state;
            cleanup?;
            return Err(error);
        }
        let committed = commit(transaction, &mut state, "storage_commit_unknown");
        store.state = state;
        committed?;
        store.usage = next;
        Ok(())
    }
}

fn apply_changes(
    transaction: &Connection,
    changes: Vec<Change>,
    tickets: &StorageTickets<'_>,
) -> Result<()> {
    // These statements belong to this rewrite and are finalized before commit
    // or rollback, releasing SQLite's copies of all bound replacement values.
    let mut replace = transaction
        .prepare("UPDATE ekdys_records SET revision=?1,value=?2 WHERE record_id=?3 AND revision=?4")
        .map_err(|_| "storage_write_failed")?;
    let mut delete = transaction
        .prepare("DELETE FROM ekdys_records WHERE record_id=?1 AND revision=?2")
        .map_err(|_| "storage_write_failed")?;
    for change in changes {
        tickets.check_cancelled()?;
        let revision = change.revision as i64;
        let affected = if let Some(value) = change.value {
            let encoded = codec::encode(value.as_slice(), Compression::Disabled)
                .map_err(|_| "storage_encoding_failed")?;
            let result = replace.execute(params![
                revision + 1,
                encoded.as_slice(),
                change.id,
                revision,
            ]);
            replace.clear_bindings();
            result
        } else {
            delete.execute(params![change.id, revision])
        }
        .map_err(|_| "storage_write_failed")?;
        if affected != 1 {
            return Err("storage_revision_conflict");
        }
    }
    Ok(())
}
