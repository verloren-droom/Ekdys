//! A complete encrypted destination is prepared before its only commit.
//! The source remains owned and borrowed until commit or explicit cancellation.

use super::{
    State, Store, Usage,
    candidate::{Rollback, StorageTickets, check_source, close_candidate, reject_candidate},
    initialize_schema, rollback, validate_context, validate_schema, validate_value, wrong_host,
};
use crate::{Context, DataKey, Result, connection, model::valid_stored_identifier};
use ekdys_core::Host;
use rusqlite::{Connection, TransactionBehavior, params, types::ValueRef};
use std::path::Path;

#[cfg(test)]
mod tests;

#[must_use = "commit or cancel the encrypted copy explicitly"]
pub struct PendingCopy<'a> {
    source: &'a mut Store,
    destination: Option<Store>,
    tickets: Option<StorageTickets<'a>>,
}

impl Store {
    /// Prepare a complete encrypted copy in a new, independently leased directory.
    /// The trusted caller must first retain the supplied key's sealed envelope.
    /// This does not publish a new current reference or retire the source key.
    /// The caller's stop condition remains borrowed through commit/cancel.
    pub fn begin_copy<'a>(
        &'a mut self,
        host: &Host,
        path: &Path,
        key: DataKey,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Result<PendingCopy<'a>> {
        let tickets = StorageTickets::begin(self, host, cancelled)?;
        tickets.check_cancelled()?;
        let key = key.into_bytes(&self.context)?;
        check_source(&mut self.state, self.location.verify())?;
        let mut location = self.location.prepare_copy(path)?;
        tickets.validate(host, &self.context)?;
        location.create()?;
        let connection = connection::open(&location, key).map_err(|failure| failure.code)?;
        let mut destination = Store {
            connection: Some(connection),
            location,
            context: self.context.clone(),
            host: self.host,
            state: State::Retired,
            usage: self.usage,
        };
        let prepared = (|| {
            let target = destination
                .connection
                .as_ref()
                .ok_or("storage_unavailable")?;
            tickets.validate(host, &self.context)?;
            connection::configure_writes(target)?;
            tickets.check_cancelled()?;
            target
                .execute_batch("BEGIN IMMEDIATE")
                .map_err(|_| "storage_write_failed")?;
            initialize_schema(target, &self.context, self.usage)?;
            let connection = self.connection.as_mut().ok_or("storage_unavailable")?;
            let transaction = check_source(
                &mut self.state,
                connection
                    .transaction_with_behavior(TransactionBehavior::Deferred)
                    .map_err(|_| "storage_record_failed"),
            )?;
            // A caller-owned cancellation observer may unwind. Retire the real
            // owner until explicit rollback reports its result; rusqlite's
            // best-effort Drop cannot make an unconfirmed snapshot healthy.
            let mut snapshot_state = self.state;
            self.state = State::Retired;
            let copied = copy_records(
                &transaction,
                target,
                &self.context,
                self.usage,
                host,
                &tickets,
                &mut snapshot_state,
            );
            // End the read snapshot even when authorization or the destination
            // failed. Only failure of the source itself retires its owner.
            let rolled_back = rollback(transaction, &mut snapshot_state);
            self.state = snapshot_state;
            rolled_back.map_err(|_| "storage_source_rollback_failed")?;
            copied.and_then(|()| tickets.check_cancelled())
        })();
        if let Err(error) = prepared {
            return Err(reject_candidate(
                &mut destination,
                error,
                Rollback::IfActive,
            ));
        }
        Ok(PendingCopy {
            source: self,
            destination: Some(destination),
            tickets: Some(tickets),
        })
    }
}

impl PendingCopy<'_> {
    pub fn cancel(mut self) -> Result<()> {
        let mut destination = self.destination.take().ok_or("storage_unavailable")?;
        close_candidate(&mut destination, Rollback::IfActive)
    }

    pub fn commit(mut self, host: &Host) -> Result<Store> {
        let prepared = (|| {
            wrong_host(host, self.source.host)?;
            check_source(&mut self.source.state, self.source.location.verify())?;
            let destination = self.destination.as_ref().ok_or("storage_unavailable")?;
            destination.location.verify()?;
            self.tickets
                .take()
                .ok_or("storage_unavailable")?
                .finish(host, &self.source.context)?;
            // Admission ends here. Later cancellation cannot turn an attempted
            // COMMIT, its synchronization, or an unknown result into a rejection.
            destination
                .connection
                .as_ref()
                .ok_or("storage_unavailable")?
                .execute_batch("COMMIT")
                .map_err(|_| "storage_commit_unknown")?;
            destination
                .location
                .synchronize()
                .map_err(|_| "storage_initialization_unknown")
        })();
        if let Err(error) = prepared {
            let mut destination = self.destination.take().ok_or("storage_unavailable")?;
            return Err(reject_candidate(
                &mut destination,
                error,
                Rollback::IfActive,
            ));
        }
        let mut destination = self.destination.take().ok_or("storage_unavailable")?;
        destination.state = State::Ready;
        Ok(destination)
    }
}

impl Drop for PendingCopy<'_> {
    fn drop(&mut self) {
        if let Some(mut destination) = self.destination.take() {
            // Abandonment never hands out a destination or makes it usable.
            // Explicit commit/cancel are the only reportable cleanup paths.
            let _ = close_candidate(&mut destination, Rollback::IfActive);
        }
    }
}

fn copy_records(
    source: &Connection,
    destination: &Connection,
    context: &Context,
    expected: Usage,
    host: &Host,
    tickets: &StorageTickets<'_>,
    state: &mut State,
) -> Result<()> {
    check_source(state, validate_schema(source))?;
    let usage = check_source(state, validate_context(source, context))?;
    if usage != expected {
        return check_source(state, Err("storage_revision_conflict"));
    }
    let mut select = check_source(
        state,
        source
            .prepare("SELECT record_id,revision,value FROM ekdys_records ORDER BY record_id")
            .map_err(|_| "storage_record_failed"),
    )?;
    let mut insert = destination
        .prepare("INSERT INTO ekdys_records VALUES(?1,?2,?3)")
        .map_err(|_| "storage_write_failed")?;
    let mut rows = check_source(state, select.query([]).map_err(|_| "storage_record_failed"))?;
    let (mut records, mut bytes) = (0i64, 0i64);
    loop {
        tickets.validate(host, context)?;
        let Some(row) = check_source(state, rows.next().map_err(|_| "storage_record_failed"))?
        else {
            break;
        };
        let identifier =
            match check_source(state, row.get_ref(0).map_err(|_| "storage_record_failed"))? {
                ValueRef::Text(value) => std::str::from_utf8(value)
                    .ok()
                    .filter(|value| valid_stored_identifier(value)),
                _ => None,
            };
        let Some(identifier) = identifier else {
            return check_source(state, Err("storage_record_failed"));
        };
        let revision = check_source(
            state,
            row.get::<_, i64>(1).map_err(|_| "storage_record_failed"),
        )?;
        let value = match check_source(state, row.get_ref(2).map_err(|_| "storage_record_failed"))?
        {
            ValueRef::Blob(value) => value,
            _ => return check_source(state, Err("storage_record_failed")),
        };
        if revision < 1 || revision > usage.revision {
            return check_source(state, Err("storage_record_failed"));
        }
        let logical_bytes = check_source(state, validate_value(value))?;
        records = check_source(state, records.checked_add(1).ok_or("storage_record_failed"))?;
        bytes = check_source(
            state,
            bytes
                .checked_add(logical_bytes as i64)
                .ok_or("storage_record_failed"),
        )?;
        if records > usage.records || bytes > usage.bytes {
            return check_source(state, Err("storage_record_failed"));
        }
        // The validated encoded row stays borrowed through the destination's
        // synchronous INSERT; no re-encoding or encoded copy is needed.
        // Compressed validation used a bounded temporary plaintext buffer.
        tickets.check_cancelled()?;
        let changed = insert
            .execute(params![identifier, revision, value])
            .map_err(|_| "storage_write_failed")?;
        if changed != 1 {
            return Err("storage_write_failed");
        }
    }
    if records != usage.records || bytes != usage.bytes {
        return check_source(state, Err("storage_record_failed"));
    }
    tickets.check_cancelled()
}
