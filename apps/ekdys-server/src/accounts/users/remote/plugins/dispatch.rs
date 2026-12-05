//! The account thread retains the session and certifies each sensitive boundary.
use crate::{
    Command,
    engine::{DataOutcome, DataResult, Engine, RequestControl},
    queue::Sender,
};
use ekdys_peer::account::plugins::CallReply;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    time::Instant,
};
use zeroize::Zeroizing;

enum Progress {
    Check(SyncSender<Result<(), &'static str>>),
    Finish(CallReply),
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
}

impl AccountData {
    pub(super) fn submit(
        bus: &Sender<Command>,
        account: String,
        registered_accounts: bool,
        route: (&Arc<str>, &Arc<str>),
        value: &str,
        deadline: Instant,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> CallReply {
        if Instant::now() >= deadline {
            return CallReply::Rejected;
        }
        let (progress, received) = mpsc::sync_channel(1);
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
            }))
            .is_err()
        {
            return CallReply::Rejected;
        }
        loop {
            match received.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Progress::Check(confirmed)) if Instant::now() < deadline => {
                    if confirmed.try_send(current()).is_err() {
                        return CallReply::Unknown;
                    }
                }
                Ok(Progress::Finish(result)) if Instant::now() < deadline => return result,
                _ => return CallReply::Unknown,
            }
        }
    }

    pub(crate) fn dispatch(self, engine: &mut Engine, shutdown: &AtomicBool) {
        let check = || {
            crate::check_current(self.deadline)?;
            let (confirmed, checked) = mpsc::sync_channel(1);
            self.progress
                .try_send(Progress::Check(confirmed))
                .map_err(|_| "account_route_closed")?;
            checked
                .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| "account_route_closed")?
        };
        let control = RequestControl::new(&self.stopped, self.deadline, shutdown, self.deadline)
            .with_commit(&check);
        let result = self.evaluate(engine, &control);
        let _ = self.progress.try_send(Progress::Finish(reply(result)));
    }

    fn evaluate(
        &self,
        engine: &mut Engine,
        control: &RequestControl<'_>,
    ) -> Result<DataResult, &'static str> {
        #[cfg(all(feature = "sqlcipher", unix))]
        if self.registered_accounts {
            return engine.dispatch_authenticated_account_input(
                &self.account,
                &self.application,
                &self.action,
                &self.value,
                control,
            );
        }
        #[cfg(not(all(feature = "sqlcipher", unix)))]
        if self.registered_accounts {
            return Err("storage_feature_required");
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
    match result.map(DataResult::into_outcome) {
        #[cfg(feature = "sqlcipher")]
        Ok(DataOutcome::Read { value, .. }) => CallReply::Read(value.unwrap_or_default()),
        #[cfg(feature = "sqlcipher")]
        Ok(DataOutcome::Committed { value, .. }) => CallReply::Committed(value.unwrap_or_default()),
        Ok(DataOutcome::Unknown { .. }) => CallReply::Unknown,
        _ => CallReply::Rejected,
    }
}
