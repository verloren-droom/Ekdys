//! The account thread retains the session and certifies each sensitive boundary.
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
    // Keep the normal data receipt so widgets can reuse parseDataResult.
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
mod tests {
    use super::*;
    use crate::{engine::Evaluation, test_support};
    use ekdys_core::Capability;
    use serde_json::{Value, json};
    use std::time::Duration;

    #[test]
    fn registered_account_receives_the_revision_and_only_its_own_draft() {
        let manifest = json!({
            "formatVersion": 1, "id": "dev.test.drafts", "version": "0.1.1",
            "publisher": "dev.test", "apiVersion": 1, "target": "server", "entry": "plugin.js",
            "permissions": [
                {"capability":"host.app.handle","scope":"self","purpose":"Drafts","required":true},
                {"capability":"host.record.read","scope":"self","purpose":"Read draft","required":false},
                {"capability":"host.record.write","scope":"self","purpose":"Save draft","required":false}
            ]
        });
        let app = test_support::package(&manifest.to_string(), "drafts");
        let evaluate: Arc<Evaluation> = Arc::new(|_, raw, _, _| {
            let input: Value = serde_json::from_str(raw).unwrap();
            let output = if input["dataVersion"] != 1 {
                json!({"eventVersion":1, "state":null, "events":[], "view":{
                    "inputBinding":"view","text":"Draft", "items":[],
                    "input":{"id":"draft","label":"Draft","maxBytes":512}
                }})
            } else if input["request"]["value"] == "read" {
                json!({"dataVersion":1,"operation":"read_temporary","record":"draft"})
            } else {
                json!({"dataVersion":1,"operation":"write_temporary","record":"draft",
                    "expected":null,"value":""})
            };
            Ok(output.to_string())
        });
        let mut engine = test_support::engine(
            app,
            None,
            Duration::from_secs(60),
            evaluate,
            test_support::subject_ids(),
        )
        .unwrap();
        engine.approve_application(Capability::RecordRead).unwrap();
        engine.approve_application(Capability::RecordWrite).unwrap();
        let stopped = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(1);
        let control =
            RequestControl::new(&stopped, deadline, &stopped, deadline).with_commit(&|| Ok(()));
        let mut call = |account: &str, value: &str| {
            let (progress, _received) = mpsc::sync_channel(1);
            let request = AccountData {
                account: format!("user:{}", account.repeat(32)),
                registered_accounts: true,
                application: "dev.test.drafts".into(),
                action: "draft".into(),
                value: Zeroizing::new(value.into()),
                deadline,
                stopped: Arc::new(AtomicBool::new(false)),
                progress,
            };
            let body = match reply(request.evaluate(&mut engine, &control)) {
                CallReply::Read(body) if value == "read" => body,
                CallReply::Committed(body) if value == "save" => body,
                _ => panic!("expected an authorized account receipt"),
            };
            serde_json::from_str::<Value>(&body).unwrap()
        };
        assert_eq!(call("a", "save")["revision"], "1");
        let own = call("a", "read");
        assert_eq!(own["revision"], "1");
        assert_eq!(own["value"], "");
        let other = call("b", "read");
        assert_eq!(other["revision"], Value::Null);
        assert_eq!(other["value"], Value::Null);
    }
}
