//! Shared exact-current transaction binding; each original ledger keeps its writer.
use ekdys_peer::{
    Control,
    current::{Client, Operation, Selection},
};
use std::{cell::Cell, time::Instant};

pub(crate) struct Binding {
    client: Client,
    pending: Cell<Option<Selection>>,
}
impl Binding {
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            pending: Cell::new(None),
        }
    }
    pub(crate) fn check(
        &self,
        selected: Selection,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let operation = if self.pending.get().is_some() {
            Operation::CheckPrepared
        } else {
            Operation::Check
        };
        self.execute(selected, operation, check)
    }
    fn execute(
        &self,
        selected: Selection,
        operation: Operation,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let cancelled = || check().is_err();
        let network = Control::new(Instant::now(), &cancelled);
        network.with_release(check, |guarded| {
            self.client
                .execute(selected, operation, self.pending.get(), guarded)
        })
    }
    pub(crate) fn prepare(
        &self,
        selected: Selection,
        candidate: Selection,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if self.pending.get().is_some()
            || selected.candidate(candidate.revision, candidate.hash)? != candidate
        {
            return Err("current_candidate_invalid");
        }
        // Retain the exact candidate on any unknown response. No retry or rollback.
        self.pending.set(Some(candidate));
        self.execute(selected, Operation::Prepare, check)
    }
    pub(crate) fn complete(
        &self,
        selected: Selection,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.execute(selected, Operation::Complete, check)?;
        self.pending.set(None);
        Ok(())
    }
}
