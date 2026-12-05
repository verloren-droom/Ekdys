//! Authenticate an existing full copy before permanently closing this source.
//! Current-reference publication remains with the external trusted owner.

use super::{
    State, Store, Usage,
    candidate::{Rollback, StorageTickets, check_source, close_candidate, reject_candidate},
    rollback_connection, validate_context, validate_schema, validate_value, wrong_host,
};
use crate::{Context, DataKey, Result, connection, model::valid_stored_identifier};
use ekdys_core::Host;
use rusqlite::{Connection, Row, types::ValueRef};
use std::path::Path;

#[cfg(test)]
mod tests;

#[must_use = "commit or cancel the verified handoff explicitly"]
pub struct PendingHandoff<'a> {
    source: &'a mut Store,
    target: Option<Store>,
    tickets: Option<StorageTickets<'a>>,
    source_rollback_pending: bool,
    target_rollback_pending: bool,
}

impl Store {
    /// Fully compare an existing encrypted target without making it current.
    /// The source remains exclusively borrowed until commit or cancellation.
    /// The same caller-owned stop condition also gates final source retirement.
    pub fn begin_handoff<'a>(
        &'a mut self,
        host: &Host,
        path: &Path,
        key: DataKey,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Result<PendingHandoff<'a>> {
        let tickets = StorageTickets::begin(self, host, cancelled)?;
        tickets.check_cancelled()?;
        let key = key.into_bytes(&self.context)?;
        check_source(&mut self.state, self.location.verify())?;
        let location = self.location.prepare_handoff(path)?;
        tickets.validate(host, &self.context)?;
        let connection = connection::open(&location, key).map_err(|failure| failure.code)?;
        let target = Store {
            connection: Some(connection),
            location,
            context: self.context.clone(),
            host: self.host,
            state: State::Retired,
            usage: self.usage,
        };
        let mut pending = PendingHandoff {
            source: self,
            target: Some(target),
            tickets: Some(tickets),
            source_rollback_pending: false,
            target_rollback_pending: false,
        };
        if let Err(error) = pending.compare(host) {
            return Err(pending.reject(error));
        }
        Ok(pending)
    }
}

impl PendingHandoff<'_> {
    fn reject(mut self, error: &'static str) -> &'static str {
        match self.target.take() {
            Some(mut target) => reject_candidate(&mut target, error, Rollback::AlreadyAttempted),
            None => "storage_unavailable",
        }
    }

    fn compare(&mut self, host: &Host) -> Result<()> {
        let source = self
            .source
            .connection
            .as_ref()
            .ok_or("storage_unavailable")?;
        let target = self
            .target
            .as_ref()
            .and_then(|target| target.connection.as_ref())
            .ok_or("storage_unavailable")?;
        let tickets = self.tickets.as_ref().ok_or("storage_unavailable")?;
        let compared = (|| {
            tickets.validate(host, &self.source.context)?;
            self.source_rollback_pending = true;
            check_source(
                &mut self.source.state,
                source
                    .execute_batch("BEGIN DEFERRED")
                    .map_err(|_| "storage_record_failed"),
            )?;
            self.target_rollback_pending = true;
            target
                .execute_batch("BEGIN DEFERRED")
                .map_err(|_| "storage_record_failed")?;
            let usage = check_source(
                &mut self.source.state,
                validate_schema(source)
                    .and_then(|()| validate_context(source, &self.source.context)),
            )?;
            if usage != self.source.usage {
                return check_source(&mut self.source.state, Err("storage_revision_conflict"));
            }
            validate_schema(target)?;
            let target_usage = validate_context(target, &self.source.context)?;
            if target_usage != usage {
                return Err("storage_copy_mismatch");
            }
            compare_records(
                source,
                target,
                usage,
                host,
                &self.source.context,
                tickets,
                &mut self.source.state,
            )
        })();
        // Both snapshots are ended on every normal path, even if the other
        // owner failed. Comparison itself never changes the source's data.
        let source_failed = std::mem::take(&mut self.source_rollback_pending)
            && rollback_connection(source).is_err();
        let target_failed = std::mem::take(&mut self.target_rollback_pending)
            && rollback_connection(target).is_err();
        if source_failed {
            self.source.state = State::Retired;
        }
        match (source_failed, target_failed) {
            (true, true) => Err("storage_handoff_rollback_failed"),
            (true, false) => Err("storage_source_rollback_failed"),
            (false, true) => Err("storage_target_rollback_failed"),
            (false, false) => compared.and_then(|()| tickets.check_cancelled()),
        }
    }

    pub fn cancel(mut self) -> Result<()> {
        let mut target = self.target.take().ok_or("storage_unavailable")?;
        close_candidate(&mut target, Rollback::AlreadyAttempted)
    }

    /// End this source owner permanently after closing the verified target.
    /// No Ready target, grant, current reference or restart choice is returned.
    pub fn commit(mut self, host: &Host) -> Result<()> {
        let verified = wrong_host(host, self.source.host)
            .and_then(|()| check_source(&mut self.source.state, self.source.location.verify()))
            .and_then(|()| {
                self.tickets
                    .as_ref()
                    .ok_or("storage_unavailable")?
                    .check_cancelled()
            })
            .and_then(|()| {
                self.target
                    .as_ref()
                    .ok_or("storage_unavailable")?
                    .location
                    .synchronize()
                    .map_err(|_| "storage_initialization_unknown")
            });
        let mut target = self.target.take().ok_or("storage_unavailable")?;
        if let Err(error) = verified {
            return Err(reject_candidate(
                &mut target,
                error,
                Rollback::AlreadyAttempted,
            ));
        }
        // The target lease stays held through the final source close. A target
        // close failure leaves a healthy source active and is never a handoff.
        close_candidate(&mut target, Rollback::AlreadyAttempted)
            .map_err(|_| "storage_handoff_target_close_failed")?;
        check_source(&mut self.source.state, self.source.location.verify())?;
        self.tickets
            .take()
            .ok_or("storage_unavailable")?
            .finish(host, &self.source.context)?;
        self.source.state = State::Retired;
        let connection = self.source.connection.take().ok_or("storage_unavailable")?;
        match connection::close(connection) {
            Ok(()) => Ok(()),
            Err(connection) => {
                self.source.connection = Some(connection);
                Err("storage_handoff_source_close_failed")
            }
        }
    }
}

impl Drop for PendingHandoff<'_> {
    fn drop(&mut self) {
        // An unwinding comparison must not leave an unowned source snapshot.
        // Normal abandonment after successful comparison does not freeze it.
        if std::mem::take(&mut self.source_rollback_pending)
            && let Some(source) = self.source.connection.as_ref()
            && !source.is_autocommit()
        {
            self.source.state = State::Retired;
            let _ = rollback_connection(source);
        }
        if let Some(mut target) = self.target.take() {
            let rollback = if std::mem::take(&mut self.target_rollback_pending) {
                Rollback::IfActive
            } else {
                Rollback::AlreadyAttempted
            };
            let _ = close_candidate(&mut target, rollback);
        }
    }
}

#[derive(PartialEq, Eq)]
struct RecordView<'a> {
    identifier: &'a [u8],
    revision: i64,
    value: &'a [u8],
    logical_bytes: usize,
}

fn record<'a>(row: &'a Row<'_>, usage: Usage) -> Result<RecordView<'a>> {
    let identifier = match row.get_ref(0).map_err(|_| "storage_record_failed")? {
        ValueRef::Text(value) if std::str::from_utf8(value).is_ok_and(valid_stored_identifier) => {
            value
        }
        _ => return Err("storage_record_failed"),
    };
    let revision: i64 = row.get(1).map_err(|_| "storage_record_failed")?;
    let value = match row.get_ref(2).map_err(|_| "storage_record_failed")? {
        ValueRef::Blob(value) => value,
        _ => return Err("storage_record_failed"),
    };
    if revision < 1 || revision > usage.revision {
        return Err("storage_record_failed");
    }
    Ok(RecordView {
        identifier,
        revision,
        value,
        logical_bytes: validate_value(value)?,
    })
}

fn compare_records(
    source: &Connection,
    target: &Connection,
    usage: Usage,
    host: &Host,
    context: &Context,
    tickets: &StorageTickets<'_>,
    state: &mut State,
) -> Result<()> {
    const SELECT: &str = "SELECT record_id,revision,value FROM ekdys_records ORDER BY record_id";
    let mut source_statement = check_source(
        state,
        source.prepare(SELECT).map_err(|_| "storage_record_failed"),
    )?;
    let mut target_statement = target
        .prepare(SELECT)
        .map_err(|_| "storage_record_failed")?;
    let mut source_rows = check_source(
        state,
        source_statement
            .query([])
            .map_err(|_| "storage_record_failed"),
    )?;
    let mut target_rows = target_statement
        .query([])
        .map_err(|_| "storage_record_failed")?;
    let (mut records, mut bytes) = (0i64, 0i64);
    loop {
        tickets.validate(host, context)?;
        let source_row = check_source(
            state,
            source_rows.next().map_err(|_| "storage_record_failed"),
        )?;
        tickets.check_cancelled()?;
        let target_row = target_rows.next().map_err(|_| "storage_record_failed")?;
        match (source_row, target_row) {
            (Some(source), Some(target)) => {
                let source = check_source(state, record(source, usage))?;
                let target = record(target, usage)?;
                if source != target {
                    return Err("storage_copy_mismatch");
                }
                records =
                    check_source(state, records.checked_add(1).ok_or("storage_record_failed"))?;
                bytes = check_source(
                    state,
                    bytes
                        .checked_add(source.logical_bytes as i64)
                        .ok_or("storage_record_failed"),
                )?;
                if records > usage.records || bytes > usage.bytes {
                    return check_source(state, Err("storage_record_failed"));
                }
            }
            (None, None) => break,
            _ => return Err("storage_copy_mismatch"),
        }
    }
    if records != usage.records || bytes != usage.bytes {
        return check_source(state, Err("storage_record_failed"));
    }
    tickets.check_cancelled()
}
