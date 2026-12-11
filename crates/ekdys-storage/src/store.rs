use crate::{
    Compression, Context, DataKey, MAX_RECORD_BYTES, Record, Result, connection,
    location::Location,
    model::{valid_identifier, valid_stored_identifier},
};
use ekdys_core::{CallTicket, Capability, Host, HostIdentity, PluginState};
use ekdys_protection::{ENCODED_HEADER_BYTES, codec};
use rusqlite::{
    Connection, DropBehavior, OptionalExtension, Transaction, TransactionBehavior, params,
    types::ValueRef,
};
use std::path::Path;
use zeroize::Zeroizing;

mod backup;
mod candidate;
mod copy;
mod events;
mod handoff;
mod range;
mod rewrite;
pub use backup::BackupReceipt;
pub use copy::PendingCopy;
pub use events::EventKey;
pub use handoff::PendingHandoff;
pub use range::PendingReadRange;
pub use rewrite::{PendingRecordRewrite, RecordEdit, RecordLookup};

#[cfg(test)]
mod tests;

const DOMAIN: &str = "Ekdys encrypted records";
const APPLICATION_ID: i64 = 0x454b4453;
const WAL_CHECKPOINT_FRAMES: i64 = 256;
// Reuse the ordinary WAL allocation while bounding retained physical space.
// A large copy can exceed this between ordinary writes; it is not a hard quota.
const WAL_REUSE_BYTES: u64 = 2 * 1024 * 1024;
const META_SCHEMA: &str = "CREATE TABLE ekdys_context(id INTEGER PRIMARY KEY CHECK(id=1), domain TEXT NOT NULL, store_id BLOB NOT NULL CHECK(length(store_id)=16), plugin TEXT NOT NULL, namespace TEXT NOT NULL, max_records INTEGER NOT NULL CHECK(max_records>0 AND max_records<=4096), max_bytes INTEGER NOT NULL CHECK(max_bytes>0 AND max_bytes<=67108864), revision INTEGER NOT NULL CHECK(revision>0), total_records INTEGER NOT NULL CHECK(total_records>=0 AND total_records<=max_records), total_bytes INTEGER NOT NULL CHECK(total_bytes>=0 AND total_bytes<=max_bytes)) STRICT";
const RECORD_SCHEMA: &str = "CREATE TABLE ekdys_records(record_id TEXT PRIMARY KEY, revision INTEGER NOT NULL CHECK(revision>0), value BLOB NOT NULL CHECK(length(value)>=10 AND length(value)<=65546)) WITHOUT ROWID, STRICT";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Usage {
    revision: i64,
    records: i64,
    bytes: i64,
}

fn validate_value(value: &[u8]) -> Result<usize> {
    codec::validate(value)
        .map(|header| header.original_bytes())
        .map_err(|_| "storage_record_failed")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ready,
    Locked,
    Retired,
}

/// One current Host, fixed namespace and exclusive native connection.
pub struct Store {
    // Fields drop in declaration order: close the connection before its lease.
    connection: Option<Connection>,
    location: Location,
    context: Context,
    host: HostIdentity,
    state: State,
    usage: Usage,
}

#[must_use = "finish the read before delivering plaintext"]
pub struct PendingRead<'a> {
    store: &'a mut Store,
    ticket: CallTicket,
    record_id: String,
    record: Option<Record>,
}

#[must_use = "commit or cancel the write explicitly"]
pub struct PendingWrite<'a> {
    transaction: Option<Transaction<'a>>,
    location: &'a Location,
    state: &'a mut State,
    usage: &'a mut Usage,
    next_usage: Usage,
    host: HostIdentity,
    plugin: &'a str,
    ticket: Option<CallTicket>,
    revision: u64,
}

fn wrong_host(host: &Host, expected: HostIdentity) -> Result<()> {
    if host.identity() != expected {
        return Err("storage_wrong_host");
    }
    Ok(())
}

fn verify_location(location: &Location, state: &mut State) -> Result<()> {
    if let Err(error) = location.verify() {
        *state = State::Retired;
        return Err(error);
    }
    Ok(())
}

fn rollback_connection(connection: &Connection) -> Result<()> {
    if connection.is_autocommit() {
        return Ok(());
    }
    connection
        .execute_batch("ROLLBACK")
        .map_err(|_| "storage_rollback_failed")
}

fn rollback(mut transaction: Transaction<'_>, state: &mut State) -> Result<()> {
    // This owner reports the sole rollback attempt. The consuming rusqlite
    // convenience method would retry a failed rollback from its Drop.
    transaction.set_drop_behavior(DropBehavior::Ignore);
    if let Err(error) = rollback_connection(&transaction) {
        *state = State::Retired;
        return Err(error);
    }
    Ok(())
}

fn commit(
    mut transaction: Transaction<'_>,
    state: &mut State,
    unknown: &'static str,
) -> Result<()> {
    // Keep the transaction available for reportable cleanup after COMMIT
    // fails, instead of delegating rollback to an error-suppressing destructor.
    transaction.set_drop_behavior(DropBehavior::Ignore);
    if transaction.execute_batch("COMMIT").is_ok() {
        return Ok(());
    }
    *state = State::Retired;
    match rollback(transaction, state) {
        Ok(()) => Err(unknown),
        Err(_) if unknown == "storage_initialization_unknown" => {
            Err("storage_initialization_unknown_rollback_failed")
        }
        Err(_) => Err("storage_commit_unknown_rollback_failed"),
    }
}

fn reject<T>(connection: Connection, error: &'static str) -> Result<T> {
    Err(connection::reject(connection, error).code)
}

fn open_existing(
    location: &Location,
    key: Zeroizing<[u8; 32]>,
    context: &Context,
    expected_usage: Option<Usage>,
) -> std::result::Result<(Connection, Usage), connection::Failure> {
    let connection = connection::open(location, key)?;
    let prepared = validate_schema(&connection)
        .and_then(|()| validate_context(&connection, context))
        .and_then(|usage| validate_records(&connection, usage).map(|()| usage))
        .and_then(|usage| {
            if expected_usage.is_some_and(|expected| expected != usage) {
                return Err("storage_revision_conflict");
            }
            connection::configure_writes(&connection).map(|()| usage)
        });
    match prepared {
        Ok(usage) => Ok((connection, usage)),
        Err(error) => Err(connection::reject(connection, error)),
    }
}

fn available_host(host: &Host, plugin: &str) -> Result<()> {
    if host.authorization_locked() {
        return Err("authorization_locked");
    }
    host.status(plugin).map_err(|error| error.code())?;
    Ok(())
}

impl Store {
    /// Inspect the bound Store before administrative maintenance.
    pub fn management_usage(&mut self, host: &Host) -> Result<(u64, Option<u64>)> {
        self.check_available(host)?;
        if host.authorization_locked() {
            return Err("authorization_locked");
        }
        let disabled = host
            .status(&self.context.plugin)
            .map_err(|error| error.code())?
            .state
            != PluginState::Enabled;
        verify_location(&self.location, &mut self.state)?;
        let revision = (disabled && self.usage.records != 0).then_some(self.usage.revision as u64);
        Ok((self.usage.bytes as u64, revision))
    }

    /// Release reclaimable memory and return the usage verified for this operation.
    pub fn clear_page_cache(
        &mut self,
        host: &Host,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<(u64, Option<u64>)> {
        let usage = self.management_usage(host)?;
        check()?;
        self.connection()?
            .release_memory()
            .map_err(|_| "storage_cache_unavailable")?;
        Ok(usage)
    }

    /// Trusted administration only, with the application stopped and the exact
    /// inspected Store revision. Preserve the encrypted database and its lease.
    pub fn delete_records(
        &mut self,
        host: &Host,
        revision: u64,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let (_, current) = self.management_usage(host)?;
        if current != Some(revision) {
            return Err("storage_revision_conflict");
        }
        check()?;
        self.maintain_wal()?;
        let previous = self.usage;
        let next = Usage {
            revision: previous
                .revision
                .checked_add(1)
                .ok_or("storage_revision_exhausted")?,
            records: 0,
            bytes: 0,
        };
        let transaction = self
            .connection
            .as_mut()
            .ok_or("storage_unavailable")?
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "storage_write_failed")?;
        let prepared = (|| {
            if validate_context(&transaction, &self.context)? != previous {
                return Err("storage_revision_conflict");
            }
            // Deduplication receipts are append-only, including after maintenance.
            let has_events: bool = transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM ekdys_records WHERE record_id GLOB '!*')",
                    [],
                    |row| row.get(0),
                )
                .map_err(|_| "storage_record_failed")?;
            if has_events {
                return Err("storage_event_history_retained");
            }
            let changed = transaction
                .execute("DELETE FROM ekdys_records", [])
                .map_err(|_| "storage_write_failed")?;
            if changed as i64 != previous.records {
                return Err("storage_record_failed");
            }
            update_usage(&transaction, previous, next)?;
            verify_location(&self.location, &mut self.state)?;
            check()
        })();
        if let Err(error) = prepared {
            rollback(transaction, &mut self.state)?;
            return Err(error);
        }
        commit(transaction, &mut self.state, "storage_commit_unknown")?;
        self.usage = next;
        Ok(())
    }

    /// Explicit creation is a write and requires current authorization.
    pub fn create(path: &Path, key: DataKey, context: Context, host: &Host) -> Result<Self> {
        let ticket = host
            .begin_call(&context.plugin, Capability::StorageWrite)
            .map_err(|error| error.code())?;
        let key = key.into_bytes(&context)?;
        let mut location = Location::prepare(path, true)?;
        // Reserving the private name is a write admission point. Later expiry
        // cannot undo it; a failed initialization leaves an explicit artifact.
        host.validate_call(&context.plugin, &ticket, Capability::StorageWrite)
            .map_err(|error| error.code())?;
        location.create()?;
        let mut connection = connection::open(&location, key).map_err(|failure| failure.code)?;
        let prepared = host
            .validate_call(&context.plugin, &ticket, Capability::StorageWrite)
            .map_err(|error| error.code())
            .and_then(|()| connection::configure_writes(&connection));
        if let Err(error) = prepared {
            return reject(connection, error);
        }
        let initialized = Self::initialize(&mut connection, &context, host, ticket);
        let usage = match initialized {
            Ok(usage) => usage,
            Err(error) => return reject(connection, error),
        };
        if location.synchronize().is_err() {
            return reject(connection, "storage_initialization_unknown");
        }
        Ok(Self {
            connection: Some(connection),
            location,
            context,
            host: host.identity(),
            state: State::Ready,
            usage,
        })
    }

    /// Opening validates independently expected metadata; it never grants access.
    pub fn open(path: &Path, key: DataKey, context: Context, host: &Host) -> Result<Self> {
        available_host(host, &context.plugin)?;
        let key = key.into_bytes(&context)?;
        let location = Location::prepare(path, false)?;
        let (connection, usage) =
            open_existing(&location, key, &context, None).map_err(|failure| failure.code)?;
        Ok(Self {
            connection: Some(connection),
            location,
            context,
            host: host.identity(),
            state: State::Ready,
            usage,
        })
    }

    fn initialize(
        connection: &mut Connection,
        context: &Context,
        host: &Host,
        ticket: CallTicket,
    ) -> Result<Usage> {
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "storage_write_failed")?;
        let usage = Usage {
            revision: 1,
            records: 0,
            bytes: 0,
        };
        let prepared = (|| {
            initialize_schema(&transaction, context, usage)?;
            host.finish_call(&context.plugin, ticket, Capability::StorageWrite)
                .map_err(|error| error.code())
        })();
        if let Err(error) = prepared {
            let mut state = State::Ready;
            rollback(transaction, &mut state)?;
            return Err(error);
        }
        commit(
            transaction,
            &mut State::Ready,
            "storage_initialization_unknown",
        )?;
        Ok(usage)
    }

    fn begin(&self, host: &Host, capability: Capability) -> Result<CallTicket> {
        self.check_available(host)?;
        host.begin_call(&self.context.plugin, capability)
            .map_err(|error| error.code())
    }

    /// Observe only the original Host binding and this owner's lifecycle before
    /// a caller computes a storage action. This performs no I/O or authorization;
    /// the selected operation must still obtain and finish its own permission.
    pub fn check_available(&self, host: &Host) -> Result<()> {
        wrong_host(host, self.host)?;
        self.check_ready()
    }

    /// Recheck a retained read ticket and exact revision without copying data.
    /// Intended for a trusted consumer that retains derived bytes during I/O.
    pub fn validate_record_read(
        &mut self,
        host: &Host,
        ticket: &CallTicket,
        record_id: &str,
        expected: Option<u64>,
    ) -> Result<()> {
        if !valid_identifier(record_id) {
            return Err("storage_invalid_input");
        }
        self.validate_stored_record_read(host, ticket, record_id, expected)
    }

    fn validate_stored_record_read(
        &mut self,
        host: &Host,
        ticket: &CallTicket,
        record_id: &str,
        expected: Option<u64>,
    ) -> Result<()> {
        if !valid_stored_identifier(record_id)
            || expected.is_some_and(|r| r == 0 || r > i64::MAX as u64)
        {
            return Err("storage_invalid_input");
        }
        wrong_host(host, self.host)?;
        host.validate_call(&self.context.plugin, ticket, Capability::StorageRead)
            .map_err(|error| error.code())?;
        let current = verify_location(&self.location, &mut self.state)
            .and_then(|()| record_revision(self.connection()?, record_id));
        let current = match current {
            Ok(current) => current,
            Err(error) => {
                self.state = State::Retired;
                return Err(error);
            }
        };
        if current != expected {
            return Err("storage_revision_conflict");
        }
        Ok(())
    }

    /// The independently selected public context. Observation grants no access
    /// and does not replace an operation's original Host ticket.
    pub fn context(&self) -> &Context {
        &self.context
    }

    /// Reject unavailable write targets before a caller allocates staging.
    /// This observation reserves no permission or transaction; begin/commit
    /// still perform their own authorization and location checks.
    pub fn check_write_ready(&self, host: &Host) -> Result<()> {
        self.check_available(host)?;
        host.check_call(&self.context.plugin, Capability::StorageWrite)
            .map_err(|error| error.code())
    }

    /// Reject a new record before computing its value when writes are unavailable
    /// or the original Store has no record slots. Call only after distinguishing
    /// creation from updates or duplicate confirmation. This observation performs
    /// no I/O and reserves nothing; the write transaction still checks location,
    /// authorization, record identity and both record/byte quotas.
    pub fn check_create_ready(&self, host: &Host) -> Result<()> {
        self.check_write_ready(host)?;
        if self.usage.records >= i64::from(self.context.limits.max_records) {
            return Err("storage_quota_exceeded");
        }
        Ok(())
    }

    fn check_ready(&self) -> Result<()> {
        match self.state {
            State::Ready => Ok(()),
            State::Locked => Err("storage_locked"),
            State::Retired => Err("storage_unavailable"),
        }
    }

    fn connection(&self) -> Result<&Connection> {
        self.check_ready()?;
        self.connection.as_ref().ok_or("storage_unavailable")
    }

    /// Enumerate one page of public record keys matching a qualified prefix.
    pub fn list_record_keys(
        &mut self,
        host: &Host,
        prefix: &str,
        after: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>)> {
        if !valid_identifier(prefix)
            || !prefix.contains(':')
            || after.is_some_and(|key| !valid_identifier(key) || !key.starts_with(prefix))
        {
            return Err("storage_invalid_input");
        }
        let ticket = self.begin(host, Capability::StorageRead)?;
        verify_location(&self.location, &mut self.state)?;
        let last = prefix.as_bytes()[prefix.len() - 1];
        let upper = format!("{}{}", &prefix[..prefix.len() - 1], char::from(last + 1));
        let mut keys = self
            .connection()?
            .prepare_cached(
                "SELECT record_id FROM ekdys_records
                 WHERE record_id >= ?1 AND record_id < ?2 AND record_id > ?3
                 ORDER BY record_id LIMIT 9",
            )
            .and_then(|mut query| {
                query
                    .query_map(params![prefix, upper, after.unwrap_or("")], |row| {
                        row.get::<_, String>(0)
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|_| "storage_record_failed")?;
        if keys
            .iter()
            .any(|key| !valid_identifier(key) || !key.starts_with(prefix))
        {
            self.state = State::Retired;
            return Err("storage_record_failed");
        }
        let next = (keys.len() > 8).then(|| keys[7].clone());
        keys.truncate(8);
        verify_location(&self.location, &mut self.state)?;
        host.finish_call(&self.context.plugin, ticket, Capability::StorageRead)
            .map_err(|error| error.code())?;
        Ok((keys, next))
    }

    pub fn begin_read(&mut self, host: &Host, record_id: &str) -> Result<PendingRead<'_>> {
        if !valid_identifier(record_id) {
            return Err("storage_invalid_input");
        }
        self.begin_record_read(host, record_id)
    }

    fn begin_record_read(&mut self, host: &Host, record_id: &str) -> Result<PendingRead<'_>> {
        let ticket = self.begin(host, Capability::StorageRead)?;
        verify_location(&self.location, &mut self.state)?;
        let read = read_record(self.connection()?, record_id, self.usage.revision);
        let record = candidate::check_source(&mut self.state, read)?;
        Ok(PendingRead {
            store: self,
            ticket,
            record_id: record_id.into(),
            record,
        })
    }

    pub fn begin_write(
        &mut self,
        host: &Host,
        record_id: &str,
        expected_revision: Option<u64>,
        value: &[u8],
        compression: Compression,
    ) -> Result<PendingWrite<'_>> {
        if !valid_identifier(record_id) {
            return Err("storage_invalid_input");
        }
        self.begin_record_write(host, record_id, expected_revision, value, compression)
    }

    fn begin_record_write(
        &mut self,
        host: &Host,
        record_id: &str,
        expected_revision: Option<u64>,
        value: &[u8],
        compression: Compression,
    ) -> Result<PendingWrite<'_>> {
        if value.len() > MAX_RECORD_BYTES
            || expected_revision.is_some_and(|revision| revision == 0 || revision > i64::MAX as u64)
        {
            return Err("storage_invalid_input");
        }
        let ticket = self.begin(host, Capability::StorageWrite)?;
        verify_location(&self.location, &mut self.state)?;
        self.maintain_wal()?;
        let encoded = codec::encode(value, compression).map_err(|_| "storage_encoding_failed")?;
        host.validate_call(&self.context.plugin, &ticket, Capability::StorageWrite)
            .map_err(|error| error.code())?;
        let transaction = self
            .connection
            .as_mut()
            .ok_or("storage_unavailable")?
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "storage_write_failed")?;
        let prepared = prepare_write(
            &transaction,
            &self.context,
            self.usage,
            record_id,
            expected_revision,
            &encoded,
        );
        let (revision, next_usage) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                rollback(transaction, &mut self.state)?;
                if error == "storage_record_failed" {
                    self.state = State::Retired;
                }
                return Err(error);
            }
        };
        Ok(PendingWrite {
            transaction: Some(transaction),
            location: &self.location,
            state: &mut self.state,
            usage: &mut self.usage,
            next_usage,
            host: self.host,
            plugin: &self.context.plugin,
            ticket: Some(ticket),
            revision,
        })
    }

    fn maintain_wal(&mut self) -> Result<()> {
        let maintained = (|| {
            let (busy, frames, checkpointed): (i64, i64, i64) = self
                .connection()?
                .query_row("PRAGMA main.wal_checkpoint(NOOP)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .map_err(|_| "storage_checkpoint_failed")?;
            if busy == 1 {
                return Err("storage_checkpoint_busy");
            }
            if busy != 0 || frames < 0 || checkpointed < 0 || checkpointed > frames {
                return Err("storage_checkpoint_failed");
            }
            if frames < WAL_CHECKPOINT_FRAMES {
                return Ok(());
            }
            let wal_bytes = match self.location.wal_size() {
                Ok(bytes) => bytes,
                Err(error) => {
                    // The original native handle does not make an invalid or
                    // unavailable WAL path trustworthy again. Retain its owner
                    // for explicit close; never retry a rejected location.
                    self.state = State::Retired;
                    return Err(error);
                }
            };
            let reuse = wal_bytes <= WAL_REUSE_BYTES;
            let sql = if reuse {
                "PRAGMA main.wal_checkpoint(RESTART)"
            } else {
                "PRAGMA main.wal_checkpoint(TRUNCATE)"
            };
            let status: (i64, i64, i64) = self
                .connection()?
                .query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .map_err(|_| "storage_checkpoint_failed")?;
            match status {
                (0, frames, checkpointed) if reuse && frames >= 0 && checkpointed == frames => {
                    Ok(())
                }
                (0, 0, 0) if !reuse => Ok(()),
                (1, _, _) => Err("storage_checkpoint_busy"),
                _ => Err("storage_checkpoint_failed"),
            }
        })();
        if maintained == Err("storage_checkpoint_failed") {
            self.state = State::Retired;
        }
        maintained
    }

    /// Close the held native key and caches without releasing the owner lease.
    /// The trusted controller separately owns Host revocation and caller buffers.
    pub fn lock(&mut self) -> Result<()> {
        match self.state {
            State::Locked => return Ok(()),
            State::Retired => return Err("storage_unavailable"),
            State::Ready => {}
        }
        // Failure never reports a successfully locked owner. If the native
        // close refuses, retain its connection and lease for explicit cleanup.
        self.state = State::Retired;
        let connection = self.connection.take().ok_or("storage_unavailable")?;
        match connection::close(connection) {
            Ok(()) => {
                self.state = State::Locked;
                Ok(())
            }
            Err(connection) => {
                self.connection = Some(connection);
                Err("storage_close_failed")
            }
        }
    }

    /// Reauthenticate the existing file with a newly supplied external key.
    /// This never enables the plugin or restores any Host grant.
    pub fn unlock(&mut self, key: DataKey, host: &Host) -> Result<()> {
        wrong_host(host, self.host)?;
        match self.state {
            State::Locked => {}
            State::Ready => return Err("storage_not_locked"),
            State::Retired => return Err("storage_unavailable"),
        }
        available_host(host, &self.context.plugin)?;
        let key = key.into_bytes(&self.context)?;
        match open_existing(&self.location, key, &self.context, Some(self.usage)) {
            Ok((connection, usage)) => {
                self.connection = Some(connection);
                self.usage = usage;
                self.state = State::Ready;
                Ok(())
            }
            Err(failure) => {
                if let Some(connection) = failure.connection {
                    self.connection = Some(*connection);
                    self.state = State::Retired;
                }
                Err(failure.code)
            }
        }
    }

    /// Retire this owner and explicitly close its native connection. A failed
    /// close retains the connection until the owner explicitly retries or drops
    /// it. Native Drop cleanup remains best effort and cannot report success.
    /// The directory lease remains held until the caller drops this Store.
    pub fn close(&mut self) -> Result<()> {
        self.state = State::Retired;
        match self.connection.take() {
            Some(connection) => match connection::close(connection) {
                Ok(()) => Ok(()),
                Err(connection) => {
                    self.connection = Some(connection);
                    Err("storage_close_failed")
                }
            },
            None => Ok(()),
        }
    }
}

fn initialize_schema(connection: &Connection, context: &Context, usage: Usage) -> Result<()> {
    connection
        .execute_batch(META_SCHEMA)
        .map_err(|_| "storage_write_failed")?;
    connection
        .execute_batch(RECORD_SCHEMA)
        .map_err(|_| "storage_write_failed")?;
    connection
        .pragma_update(None, "application_id", APPLICATION_ID)
        .map_err(|_| "storage_write_failed")?;
    connection
        .pragma_update(None, "user_version", 1)
        .map_err(|_| "storage_write_failed")?;
    connection
        .execute(
            "INSERT INTO ekdys_context VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                DOMAIN,
                context.store_id.as_slice(),
                context.plugin,
                context.namespace,
                context.limits.max_records,
                context.limits.max_bytes as i64,
                usage.revision,
                usage.records,
                usage.bytes,
            ],
        )
        .map_err(|_| "storage_write_failed")?;
    Ok(())
}

impl PendingRead<'_> {
    fn validate_snapshot(&mut self, host: &Host) -> Result<()> {
        self.store.validate_stored_record_read(
            host,
            &self.ticket,
            &self.record_id,
            self.record.as_ref().map(|record| record.revision),
        )
    }

    /// Borrow authenticated bytes without cloning them, while retaining the
    /// original read ticket and exclusive Store. The callback must not deliver
    /// externally: its result is released only after the final read checks.
    pub fn with_record<T>(
        mut self,
        host: &Host,
        operation: impl FnOnce(Option<&Record>) -> T,
    ) -> Result<T> {
        self.validate_snapshot(host)?;
        let result = operation(self.record.as_ref());
        self.finish(host)?;
        Ok(result)
    }

    pub fn finish(mut self, host: &Host) -> Result<Option<Record>> {
        self.validate_snapshot(host)?;
        host.finish_call(
            &self.store.context.plugin,
            self.ticket,
            Capability::StorageRead,
        )
        .map_err(|error| error.code())?;
        Ok(self.record)
    }
}

impl PendingWrite<'_> {
    pub fn cancel(mut self) -> Result<()> {
        let transaction = self.transaction.take().ok_or("storage_unavailable")?;
        rollback(transaction, self.state)
    }

    pub fn commit(mut self, host: &Host) -> Result<u64> {
        let ticket = self.ticket.take().ok_or("storage_unavailable")?;
        let authorized = wrong_host(host, self.host)
            .and_then(|()| {
                host.validate_call(self.plugin, &ticket, Capability::StorageWrite)
                    .map_err(|error| error.code())
            })
            .and_then(|()| verify_location(self.location, self.state))
            .and_then(|()| {
                host.finish_call(self.plugin, ticket, Capability::StorageWrite)
                    .map_err(|error| error.code())
            });
        if let Err(error) = authorized {
            let transaction = self.transaction.take().ok_or("storage_unavailable")?;
            rollback(transaction, self.state)?;
            return Err(error);
        }
        let transaction = self.transaction.take().ok_or("storage_unavailable")?;
        commit(transaction, self.state, "storage_commit_unknown")?;
        *self.usage = self.next_usage;
        Ok(self.revision)
    }
}

impl Drop for PendingWrite<'_> {
    fn drop(&mut self) {
        if let Some(transaction) = self.transaction.take() {
            *self.state = State::Retired;
            // Explicit cancel/commit report errors; abandonment cannot resume.
            let _ = rollback(transaction, self.state);
        }
    }
}

fn decode_record(
    row: &rusqlite::Row<'_>,
    revision_ceiling: i64,
) -> rusqlite::Result<Option<Record>> {
    let revision: i64 = row.get(0)?;
    Ok(match row.get_ref(1)? {
        ValueRef::Blob(bytes) if revision > 0 && revision <= revision_ceiling => {
            codec::decode_borrowed(bytes).ok().map(|value| Record {
                revision: revision as u64,
                value,
            })
        }
        _ => None,
    })
}

fn read_record(
    connection: &Connection,
    record_id: &str,
    revision_ceiling: i64,
) -> Result<Option<Record>> {
    match connection
        .prepare_cached("SELECT revision,value FROM ekdys_records WHERE record_id=?1")
        .and_then(|mut statement| {
            statement.query_row([record_id], |row| decode_record(row, revision_ceiling))
        })
        .optional()
    {
        Ok(Some(Some(record))) => Ok(Some(record)),
        Ok(None) => Ok(None),
        _ => Err("storage_record_failed"),
    }
}

fn record_revision(connection: &Connection, record_id: &str) -> Result<Option<u64>> {
    let revision = connection
        .prepare_cached("SELECT revision FROM ekdys_records WHERE record_id=?1")
        .and_then(|mut statement| statement.query_row([record_id], |row| row.get::<_, i64>(0)))
        .optional()
        .map_err(|_| "storage_record_failed")?;
    match revision {
        Some(revision) if revision > 0 => Ok(Some(revision as u64)),
        None => Ok(None),
        _ => Err("storage_record_failed"),
    }
}

fn validate_schema(connection: &Connection) -> Result<()> {
    let application: i64 = connection
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .map_err(|_| "storage_schema_failed")?;
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| "storage_schema_failed")?;
    if application != APPLICATION_ID || version != 1 {
        return Err("storage_schema_failed");
    }
    let mut statement = connection
        .prepare("SELECT name,sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY name")
        .map_err(|_| "storage_schema_failed")?;
    let mut rows = statement.query([]).map_err(|_| "storage_schema_failed")?;
    for (name, sql) in [
        ("ekdys_context", META_SCHEMA),
        ("ekdys_records", RECORD_SCHEMA),
    ] {
        let row = rows
            .next()
            .map_err(|_| "storage_schema_failed")?
            .ok_or("storage_schema_failed")?;
        if !matches!(row.get_ref(0).map_err(|_| "storage_schema_failed")?, ValueRef::Text(value) if value == name.as_bytes())
            || !matches!(row.get_ref(1).map_err(|_| "storage_schema_failed")?, ValueRef::Text(value) if value == sql.as_bytes())
        {
            return Err("storage_schema_failed");
        }
    }
    if rows.next().map_err(|_| "storage_schema_failed")?.is_some() {
        return Err("storage_schema_failed");
    }
    Ok(())
}

fn validate_context(connection: &Connection, context: &Context) -> Result<Usage> {
    let (matches, usage) = connection.query_row("SELECT domain,store_id,plugin,namespace,max_records,max_bytes,revision,total_records,total_bytes,(SELECT count(*) FROM ekdys_context) FROM ekdys_context WHERE id=1", [], |row| {
        let matches = matches!(row.get_ref(0)?, ValueRef::Text(value) if value == DOMAIN.as_bytes())
            && matches!(row.get_ref(1)?, ValueRef::Blob(id) if id == context.store_id.as_slice())
            && matches!(row.get_ref(2)?, ValueRef::Text(value) if value == context.plugin.as_bytes())
            && matches!(row.get_ref(3)?, ValueRef::Text(value) if value == context.namespace.as_bytes())
            && row.get::<_,i64>(4)? == i64::from(context.limits.max_records)
            && row.get::<_,i64>(5)? == context.limits.max_bytes as i64
            && row.get::<_,i64>(9)? == 1;
        Ok((matches, Usage { revision: row.get(6)?, records: row.get(7)?, bytes: row.get(8)? }))
    }).map_err(|_| "storage_context_failed")?;
    if !matches
        || usage.revision < 1
        || usage.records < 0
        || usage.records > i64::from(context.limits.max_records)
        || usage.bytes < 0
        || usage.bytes > context.limits.max_bytes as i64
    {
        return Err("storage_context_failed");
    }
    Ok(usage)
}

fn validate_records(connection: &Connection, usage: Usage) -> Result<()> {
    let mut statement = connection
        .prepare("SELECT record_id,revision,value FROM ekdys_records")
        .map_err(|_| "storage_record_failed")?;
    let mut rows = statement.query([]).map_err(|_| "storage_record_failed")?;
    let (mut records, mut bytes) = (0i64, 0i64);
    while let Some(row) = rows.next().map_err(|_| "storage_record_failed")? {
        let valid_id = matches!(row.get_ref(0).map_err(|_| "storage_record_failed")?, ValueRef::Text(value)
            if std::str::from_utf8(value).is_ok_and(valid_stored_identifier));
        let revision: i64 = row.get(1).map_err(|_| "storage_record_failed")?;
        let size = match row.get_ref(2).map_err(|_| "storage_record_failed")? {
            ValueRef::Blob(value) => validate_value(value)? as i64,
            _ => return Err("storage_record_failed"),
        };
        if !valid_id || revision < 1 || revision > usage.revision {
            return Err("storage_record_failed");
        }
        records = records.checked_add(1).ok_or("storage_record_failed")?;
        bytes = bytes.checked_add(size).ok_or("storage_record_failed")?;
        if records > usage.records || bytes > usage.bytes {
            return Err("storage_record_failed");
        }
    }
    if records != usage.records || bytes != usage.bytes {
        return Err("storage_record_failed");
    }
    Ok(())
}

fn prepare_write(
    transaction: &Transaction<'_>,
    context: &Context,
    usage: Usage,
    record_id: &str,
    expected: Option<u64>,
    value: &[u8],
) -> Result<(u64, Usage)> {
    let logical_bytes = codec::parse_header(
        value
            .get(..ENCODED_HEADER_BYTES)
            .ok_or("storage_record_failed")?,
        value.len(),
    )
    .map_err(|_| "storage_record_failed")?
    .original_bytes();
    if validate_context(transaction, context)? != usage {
        return Err("storage_revision_conflict");
    }
    let current = transaction
        .query_row(
            "SELECT revision,value FROM ekdys_records WHERE record_id=?1",
            [record_id],
            |row| {
                let size = match row.get_ref(1)? {
                    ValueRef::Blob(value) => validate_value(value).map(|bytes| bytes as i64),
                    _ => Err("storage_record_failed"),
                };
                Ok((row.get::<_, i64>(0)?, size))
            },
        )
        .optional()
        .map_err(|_| "storage_record_failed")?;
    let current = current
        .map(|(revision, bytes)| bytes.map(|bytes| (revision, bytes)))
        .transpose()?;
    if current.is_some_and(|(revision, size)| {
        revision < 1
            || revision > usage.revision
            || size < 0
            || size > MAX_RECORD_BYTES as i64
            || size > usage.bytes
    }) {
        return Err("storage_record_failed");
    }
    if current.map(|(revision, _)| revision as u64) != expected {
        return Err("storage_revision_conflict");
    }
    let (old_revision, old_bytes) = current.unwrap_or((0, 0));
    let revision = if current.is_none() && !record_id.starts_with('!') {
        // The previous global revision exceeds all revisions retired by earlier deletes.
        usage.revision
    } else {
        old_revision
            .checked_add(1)
            .ok_or("storage_revision_exhausted")?
    };
    let next = Usage {
        revision: usage
            .revision
            .checked_add(1)
            .ok_or("storage_revision_exhausted")?,
        records: usage
            .records
            .checked_add(if current.is_none() { 1 } else { 0 })
            .ok_or("storage_quota_exceeded")?,
        bytes: usage
            .bytes
            .checked_sub(old_bytes)
            .and_then(|bytes| bytes.checked_add(logical_bytes as i64))
            .ok_or("storage_quota_exceeded")?,
    };
    if next.records > i64::from(context.limits.max_records)
        || next.bytes > context.limits.max_bytes as i64
    {
        return Err("storage_quota_exceeded");
    }
    let changed = if current.is_some() {
        transaction.execute(
            "UPDATE ekdys_records SET revision=?1,value=?2 WHERE record_id=?3 AND revision=?4",
            params![revision, value, record_id, old_revision],
        )
    } else {
        transaction.execute(
            "INSERT INTO ekdys_records VALUES(?1,?2,?3)",
            params![record_id, revision, value],
        )
    }
    .map_err(|_| "storage_write_failed")?;
    if changed != 1 {
        return Err("storage_revision_conflict");
    }
    update_usage(transaction, usage, next)?;
    Ok((revision as u64, next))
}

fn update_usage(transaction: &Transaction<'_>, previous: Usage, next: Usage) -> Result<()> {
    let changed = transaction.execute(
        "UPDATE ekdys_context SET revision=?1,total_records=?2,total_bytes=?3 WHERE id=1 AND revision=?4",
        params![next.revision, next.records, next.bytes, previous.revision],
    ).map_err(|_| "storage_write_failed")?;
    if changed != 1 {
        return Err("storage_revision_conflict");
    }
    Ok(())
}
