//! Private ownership and authorization shared by copy and handoff candidates.

use super::{State, Store, rollback_connection};
use crate::{Context, Result, connection};
use ekdys_core::{CallTicket, Capability, Host};

/// The two Host tickets and the borrowed stop condition belong to one
/// maintenance operation, including its later final authorization.
pub(super) struct StorageTickets<'a> {
    read: CallTicket,
    write: CallTicket,
    cancelled: &'a dyn Fn() -> bool,
}

impl<'a> StorageTickets<'a> {
    pub(super) fn begin(
        store: &Store,
        host: &Host,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Result<Self> {
        Ok(Self {
            read: store.begin(host, Capability::StorageRead)?,
            write: store.begin(host, Capability::StorageWrite)?,
            cancelled,
        })
    }

    pub(super) fn validate(&self, host: &Host, context: &Context) -> Result<()> {
        host.validate_call(&context.plugin, &self.read, Capability::StorageRead)
            .map_err(|error| error.code())?;
        host.validate_call(&context.plugin, &self.write, Capability::StorageWrite)
            .map_err(|error| error.code())?;
        self.check_cancelled()
    }

    /// Observe the caller's lifetime without changing source health or either
    /// Host authorization ticket.
    pub(super) fn check_cancelled(&self) -> Result<()> {
        if (self.cancelled)() {
            return Err("storage_cancelled");
        }
        Ok(())
    }

    pub(super) fn finish(self, host: &Host, context: &Context) -> Result<()> {
        self.check_cancelled()?;
        let read = host
            .finish_call(&context.plugin, self.read, Capability::StorageRead)
            .map_err(|error| error.code());
        let write = host
            .finish_call(&context.plugin, self.write, Capability::StorageWrite)
            .map_err(|error| error.code());
        read.and(write)
    }
}

pub(super) fn check_source<T>(state: &mut State, result: Result<T>) -> Result<T> {
    if result.is_err() {
        *state = State::Retired;
    }
    result
}

/// A caller that already reported rollback must not repeat it during close.
pub(super) enum Rollback {
    IfActive,
    AlreadyAttempted,
}

/// Always attempt native close after any required rollback, retaining a failed
/// connection before the independently held destination lease is released.
pub(super) fn close_candidate(destination: &mut Store, rollback: Rollback) -> Result<()> {
    let rollback_failed = matches!(rollback, Rollback::IfActive)
        && destination
            .connection
            .as_ref()
            .is_some_and(|connection| rollback_connection(connection).is_err());
    let close_failed = match destination.connection.take() {
        Some(connection) => match connection::close(connection) {
            Ok(()) => false,
            Err(connection) => {
                destination.connection = Some(connection);
                true
            }
        },
        None => false,
    };
    match (rollback_failed, close_failed) {
        (false, false) => Ok(()),
        (true, false) => Err("storage_rollback_failed"),
        (false, true) => Err("storage_close_failed"),
        (true, true) => Err("storage_rollback_close_failed"),
    }
}

pub(super) fn reject_candidate(
    destination: &mut Store,
    error: &'static str,
    rollback: Rollback,
) -> &'static str {
    let cleanup = close_candidate(destination, rollback).err();
    match (error, cleanup) {
        ("storage_commit_unknown", Some("storage_rollback_failed")) => {
            "storage_commit_unknown_rollback_failed"
        }
        ("storage_commit_unknown", Some("storage_close_failed")) => {
            "storage_commit_unknown_close_failed"
        }
        ("storage_commit_unknown", Some(_)) => "storage_commit_unknown_rollback_close_failed",
        ("storage_initialization_unknown", Some(_)) => {
            "storage_initialization_unknown_close_failed"
        }
        ("storage_source_rollback_failed", Some("storage_rollback_failed")) => {
            "storage_source_rollback_target_rollback_failed"
        }
        ("storage_source_rollback_failed", Some("storage_close_failed")) => {
            "storage_source_rollback_target_close_failed"
        }
        ("storage_source_rollback_failed", Some(_)) => {
            "storage_source_rollback_target_rollback_close_failed"
        }
        ("storage_target_rollback_failed", Some("storage_close_failed")) => {
            "storage_target_rollback_close_failed"
        }
        ("storage_handoff_rollback_failed", Some("storage_close_failed")) => {
            "storage_handoff_rollback_close_failed"
        }
        (_, Some(cleanup)) => cleanup,
        (error, None) => error,
    }
}
