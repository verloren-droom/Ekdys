//! Current Host authorization at the encrypted record boundary, not key recovery.
pub(crate) mod failures;

use crate::{MAX_RECORD_BYTES, Result, close, configure_writes, open, verify_context};
use ekdys_core::{CallTicket, Capability, Host, HostIdentity};
use rusqlite::{Connection, Transaction, TransactionBehavior, params, types::ValueRef};
use serde_json::Value;
use std::path::Path;
use zeroize::Zeroizing;

// A maintenance trigger, not a hard byte quota: one transaction may cross it.
const WAL_CHECKPOINT_FRAMES: i64 = 256;

pub(crate) struct Store {
    connection: Connection,
    engine: Value,
    host: HostIdentity,
    plugin: String,
    usable: bool,
}

#[must_use = "finish the read explicitly before releasing its plaintext"]
pub(crate) struct PendingRead<'a> {
    store: &'a mut Store,
    ticket: CallTicket,
    revision: i64,
    plaintext: Zeroizing<Vec<u8>>,
}

#[must_use = "commit or cancel the transaction explicitly"]
pub(crate) struct PendingWrite<'a> {
    transaction: Option<Transaction<'a>>,
    usable: &'a mut bool,
    host: HostIdentity,
    plugin: &'a str,
    ticket: CallTicket,
    revision: i64,
}

fn authorize(host: &Host, expected: HostIdentity) -> Result<()> {
    if host.identity() != expected {
        return Err("storage_wrong_host");
    }
    Ok(())
}

fn record_revision(connection: &Connection) -> Result<i64> {
    let revision: i64 = connection
        .query_row(
            "SELECT revision FROM verification_records WHERE id=1",
            [],
            |row| row.get(0),
        )
        .map_err(|_| "storage_record_failed")?;
    if revision < 1 {
        return Err("storage_record_failed");
    }
    Ok(revision)
}

fn rollback(transaction: Transaction<'_>, usable: &mut bool) -> Result<()> {
    // Errors such as SQLITE_FULL can already roll the whole transaction back.
    // Check that real state before issuing another ROLLBACK: a clean automatic
    // rollback must preserve the original write error and usable connection.
    if !transaction.is_autocommit() && transaction.rollback().is_err() {
        *usable = false;
        return Err("storage_rollback_failed");
    }
    Ok(())
}

impl Store {
    pub(crate) fn open(
        path: &Path,
        key: &[u8; 32],
        store_id: &[u8; 16],
        host: &Host,
        plugin: &str,
    ) -> Result<Self> {
        host.status(plugin).map_err(|error| error.code())?;
        let (connection, engine) = open(path, key)?;
        let prepared = verify_context(&connection, store_id, plugin)
            .and_then(|()| configure_writes(&connection));
        if let Err(error) = prepared {
            close(connection)?;
            return Err(error);
        }
        Ok(Self {
            connection,
            engine,
            host: host.identity(),
            plugin: plugin.into(),
            usable: true,
        })
    }

    fn begin(&self, host: &Host, capability: Capability) -> Result<CallTicket> {
        authorize(host, self.host)?;
        if !self.usable {
            return Err("storage_unavailable");
        }
        host.begin_call(&self.plugin, capability)
            .map_err(|error| error.code())
    }

    pub(crate) fn engine(&self) -> &Value {
        &self.engine
    }

    fn maintain_wal(&mut self) -> Result<()> {
        let maintained = (|| {
            let (busy, frames, checkpointed): (i64, i64, i64) = self
                .connection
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
            // Maintain before BEGIN, so failure cannot misreport a new commit.
            // A busy checkpoint may already have copied older committed pages.
            let status: (i64, i64, i64) = self
                .connection
                .query_row("PRAGMA main.wal_checkpoint(TRUNCATE)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .map_err(|_| "storage_checkpoint_failed")?;
            match status {
                (0, 0, 0) => Ok(()),
                (1, _, _) => Err("storage_checkpoint_busy"),
                _ => Err("storage_checkpoint_failed"),
            }
        })();
        if maintained == Err("storage_checkpoint_failed") {
            self.usable = false;
        }
        maintained
    }

    pub(crate) fn begin_read(&mut self, host: &Host) -> Result<PendingRead<'_>> {
        let ticket = self.begin(host, Capability::StorageRead)?;
        let (revision, plaintext) = self
            .connection
            .query_row(
                "SELECT revision, value FROM verification_records WHERE id=1",
                [],
                |row| {
                    let revision = row.get::<_, i64>(0)?;
                    let value = row.get_ref(1)?;
                    Ok(match value {
                        ValueRef::Blob(bytes)
                            if revision > 0 && bytes.len() <= MAX_RECORD_BYTES =>
                        {
                            Some((revision, Zeroizing::new(bytes.to_vec())))
                        }
                        _ => None,
                    })
                },
            )
            .map_err(|_| "storage_record_failed")?
            .ok_or("storage_record_failed")?;
        Ok(PendingRead {
            store: self,
            ticket,
            revision,
            plaintext,
        })
    }

    pub(crate) fn begin_write(&mut self, host: &Host, value: &[u8]) -> Result<PendingWrite<'_>> {
        if value.len() > MAX_RECORD_BYTES {
            return Err("storage_invalid_input");
        }
        let ticket = self.begin(host, Capability::StorageWrite)?;
        self.maintain_wal()?;
        // Maintenance can wait for readers and cross this ticket's lifetime.
        host.validate_call(&self.plugin, &ticket, Capability::StorageWrite)
            .map_err(|error| error.code())?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "storage_write_failed")?;
        let prepared = (|| {
            let current = record_revision(&transaction)?;
            let revision = current.checked_add(1).ok_or("storage_revision_exhausted")?;
            let changed = transaction.execute(
                "UPDATE verification_records SET revision=?1, value=?2 WHERE id=1 AND revision=?3",
                params![revision, value, current],
            ).map_err(|_| "storage_write_failed")?;
            if changed != 1 {
                return Err("storage_revision_conflict");
            }
            Ok(revision)
        })();
        let revision = match prepared {
            Ok(revision) => revision,
            Err(error) => {
                rollback(transaction, &mut self.usable)?;
                return Err(error);
            }
        };
        Ok(PendingWrite {
            transaction: Some(transaction),
            usable: &mut self.usable,
            host: self.host,
            plugin: &self.plugin,
            ticket,
            revision,
        })
    }

    pub(crate) fn close(self) -> Result<()> {
        close(self.connection)
    }
}

impl PendingRead<'_> {
    pub(crate) fn finish(self, host: &Host) -> Result<Zeroizing<Vec<u8>>> {
        authorize(host, self.store.host)?;
        host.validate_call(&self.store.plugin, &self.ticket, Capability::StorageRead)
            .map_err(|error| error.code())?;
        let current = record_revision(&self.store.connection);
        // SQL can block or fail. Recheck after it, directly before delivery,
        // while retaining authorization priority over a version/storage error.
        host.finish_call(&self.store.plugin, self.ticket, Capability::StorageRead)
            .map_err(|error| error.code())?;
        if current? != self.revision {
            return Err("storage_revision_conflict");
        }
        Ok(self.plaintext)
    }
}

impl PendingWrite<'_> {
    fn rollback(&mut self) -> Result<()> {
        let transaction = self.transaction.take().ok_or("storage_unavailable")?;
        rollback(transaction, self.usable)
    }

    pub(crate) fn cancel(mut self) -> Result<()> {
        self.rollback()
    }

    pub(crate) fn commit(mut self, host: &Host) -> Result<u64> {
        let authorized = authorize(host, self.host).and_then(|()| {
            host.validate_call(self.plugin, &self.ticket, Capability::StorageWrite)
                .map_err(|error| error.code())
        });
        if let Err(error) = authorized {
            self.rollback()?;
            return Err(error);
        }
        let transaction = self.transaction.take().ok_or("storage_unavailable")?;
        if transaction.commit().is_err() {
            // COMMIT may have reached durable storage. Do not report rejection
            // or reuse this connection as if the candidate certainly rolled back.
            *self.usable = false;
            return Err("storage_commit_unknown");
        }
        Ok(self.revision as u64)
    }
}

impl Drop for PendingWrite<'_> {
    fn drop(&mut self) {
        if let Some(transaction) = self.transaction.take() {
            // Explicit completion reports rollback failures. Unwind/abandonment
            // only gets a conservative fallback: this connection cannot resume.
            *self.usable = false;
            let _ = rollback(transaction, self.usable);
        }
    }
}
