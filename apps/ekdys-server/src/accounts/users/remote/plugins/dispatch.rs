//! The account thread retains the session and certifies each sensitive boundary.
use super::Caller;
use crate::{
    Command,
    engine::{DataOutcome, DataResult, Engine, RequestControl},
    queue::Sender,
};
use ekdys_peer::account::plugins::{CallReply, MAX_REPLY_BYTES};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::Instant,
};
use zeroize::Zeroizing;

enum Progress {
    Check,
    Publish,
    Finish(Result<DataResult, &'static str>),
}

pub struct AccountData {
    account: String,
    registered_accounts: bool,
    application: Arc<str>,
    action: Arc<str>,
    value: Zeroizing<String>,
    deadline: Instant,
    stopped: Arc<AtomicBool>,
    progress: SyncSender<Progress>,
    authorized: Receiver<()>,
}

impl AccountData {
    pub(super) fn submit(
        bus: &Sender<Command>,
        registered_accounts: bool,
        route: (&Arc<str>, &Arc<str>),
        value: &str,
        caller: &mut Caller<'_, '_>,
    ) -> Result<CallReply, &'static str> {
        let deadline = caller.deadline;
        let account = caller.authorize(|identity| identity.id().to_owned())?;
        if Instant::now() >= deadline {
            return Ok(CallReply::Rejected);
        }
        let (progress, received) = mpsc::sync_channel(1);
        // The actor never advances a stage until the connection acknowledges it.
        let (approval, authorized) = mpsc::sync_channel(1);
        let stopped = Arc::new(AtomicBool::new(false));
        struct Cancel(Arc<AtomicBool>);
        impl Drop for Cancel {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let _cancel = Cancel(stopped.clone());
        if bus
            .try_send(Command::AccountData(Self {
                account,
                registered_accounts,
                application: route.0.clone(),
                action: route.1.clone(),
                value: Zeroizing::new(value.to_owned()),
                deadline,
                stopped,
                progress,
                authorized,
            }))
            .is_err()
        {
            return Ok(CallReply::Rejected);
        }
        let confirm = || Instant::now() < deadline && approval.try_send(()).is_ok();
        let completed = loop {
            match received.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Progress::Check) if Instant::now() < deadline => {
                    caller.authorize(|_| ())?;
                    if !confirm() {
                        break None;
                    }
                }
                Ok(Progress::Publish) if Instant::now() < deadline => {
                    break caller.authorize(|_| {
                        if !confirm() {
                            return None;
                        }
                        // Publication is the final stage. An in-flight commit cannot
                        // be interrupted by a deadline or interleaved with revocation.
                        // The actor either finishes it or drops the only sender.
                        received.recv().ok()
                    })?;
                }
                result => break result.ok(),
            }
        };
        // Receipt encoding belongs to the connection, outside the directory lock.
        Ok(match completed {
            Some(Progress::Finish(result)) if Instant::now() < deadline => reply(result),
            _ => CallReply::Unknown,
        })
    }

    fn authorize(&self, stage: Progress) -> Result<(), &'static str> {
        crate::check_current(self.deadline)?;
        self.progress
            .try_send(stage)
            .map_err(|_| "account_route_closed")?;
        self.authorized
            .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| "account_route_closed")
    }

    pub(crate) fn dispatch(self, engine: &mut Engine, shutdown: &AtomicBool) {
        let check = || self.authorize(Progress::Check);
        let publish = || self.authorize(Progress::Publish);
        let control = RequestControl::new(&self.stopped, self.deadline, shutdown, self.deadline)
            .with_data_checks(&check, &publish);
        let result = self.evaluate(engine, &control);
        let _ = self.progress.try_send(Progress::Finish(result));
    }

    fn evaluate(
        &self,
        engine: &mut Engine,
        control: &RequestControl<'_>,
    ) -> Result<DataResult, &'static str> {
        if self.registered_accounts {
            return engine.dispatch_authenticated_account_input(
                &self.account,
                &self.application,
                &self.action,
                &self.value,
                control,
            );
        }
        let subject = crate::subjects::account_subject(&self.account)?;
        engine.dispatch_selected_data(
            &subject,
            &self.application,
            &self.action,
            &self.value,
            control,
        )
    }
}

pub(super) fn reply(result: Result<DataResult, &'static str>) -> CallReply {
    // A temporary record needs its revision for the next conditional write.
    // Keep the normal data receipt so widgets can reuse storage.parseResult.
    if let Ok(result) = &result {
        match result.outcome() {
            DataOutcome::Read {
                operation: "read_temporary",
                ..
            } => {
                return temporary_receipt(result).map_or(CallReply::Rejected, CallReply::Read);
            }
            DataOutcome::Committed {
                operation: "write_temporary",
                ..
            } => {
                return temporary_receipt(result).map_or(CallReply::Unknown, CallReply::Committed);
            }
            _ => {}
        }
    }
    match result.map(DataResult::into_outcome) {
        Ok(DataOutcome::Read { value, .. }) => CallReply::Read(value.unwrap_or_default()),
        Ok(DataOutcome::Committed { value, .. }) => CallReply::Committed(value.unwrap_or_default()),
        Ok(DataOutcome::Unknown { .. }) => CallReply::Unknown,
        _ => CallReply::Rejected,
    }
}

fn temporary_receipt(result: &DataResult) -> Option<Zeroizing<String>> {
    let body = Zeroizing::new(serde_json::to_string(result).ok()?);
    (body.len() <= MAX_REPLY_BYTES).then_some(body)
}

#[cfg(test)]
mod tests;
