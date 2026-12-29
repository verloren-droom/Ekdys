use super::super::{
    DirectoryAccess, MailControl, PluginApplication, PluginSessionPolicy, PluginSessions,
    UserDirectory, UserSession, protocol,
};
use super::*;
use crate::{
    accounts::users::tests::{Directory, Mail, activate, control},
    engine::Evaluation,
    queue, test_support,
};
use ekdys_core::Capability;
use serde_json::{Value, json};
use std::{
    sync::{Mutex, TryLockError},
    thread,
    time::Duration,
};

fn drafts(on_write: impl Fn() + Send + Sync + 'static) -> Engine {
    let manifest = json!({
        "formatVersion": 1, "name": "dev.test.drafts", "version": "0.1.1",
        "apiVersion": 1, "target": "server", "main": "plugin.js",
        "permissions": [
            {"capability":"host.app.handle","scope":"self","purpose":"Drafts","required":true},
            {"capability":"host.record.read","scope":"self","purpose":"Read draft","required":false},
            {"capability":"host.record.write","scope":"self","purpose":"Save draft","required":false}
        ]
    });
    let app = test_support::package(&manifest.to_string(), "drafts");
    let evaluate: Arc<Evaluation> = Arc::new(move |_, raw, _, _| {
        let input: Value = serde_json::from_str(raw).unwrap();
        let output = if input["dataVersion"] != 1 {
            json!({"eventVersion":1, "state":null, "events":[], "view":{
                "inputBinding":"view","text":"Draft", "items":[],
                "input":{"id":"draft","label":"Draft","maxBytes":512}
            }})
        } else if input["request"]["value"] == "read" {
            json!({"dataVersion":1,"operation":"read_temporary","record":"draft"})
        } else {
            on_write();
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
    engine
}

fn direct(engine: &mut Engine, account: &str, value: &str) -> Value {
    let stopped = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(1);
    let control =
        RequestControl::new(&stopped, deadline, &stopped, deadline).with_commit(&|| Ok(()));
    let result = engine.dispatch_authenticated_account_input(
        account,
        "dev.test.drafts",
        "draft",
        value,
        &control,
    );
    let body = match reply(result) {
        CallReply::Read(body) if value == "read" => body,
        CallReply::Committed(body) if value == "save" => body,
        _ => panic!("expected an authorized account receipt"),
    };
    serde_json::from_str::<Value>(&body).unwrap()
}

#[test]
fn registered_account_receives_the_revision_and_only_its_own_draft() {
    let mut engine = drafts(|| {});
    let first = format!("user:{}", "a".repeat(32));
    let second = format!("user:{}", "b".repeat(32));
    assert_eq!(direct(&mut engine, &first, "save")["revision"], "1");
    let own = direct(&mut engine, &first, "read");
    assert_eq!(own["revision"], "1");
    assert_eq!(own["value"], "");
    let other = direct(&mut engine, &second, "read");
    assert_eq!(other["revision"], Value::Null);
    assert_eq!(other["value"], Value::Null);
}

struct Account {
    directory: Arc<Mutex<UserDirectory>>,
    session: UserSession,
    id: String,
    password: Zeroizing<String>,
    _storage: Directory,
}

impl Account {
    fn new(control: &MailControl<'_>) -> Self {
        let storage = Directory::new();
        let mut owner = storage.init(control);
        let (id, password) = activate(&mut owner, &mut Mail::new(), "draft@example.test", control);
        let session = owner
            .login(&id, &password, Instant::now(), control)
            .unwrap();
        Self {
            directory: Arc::new(Mutex::new(owner)),
            session,
            id,
            password,
            _storage: storage,
        }
    }

    fn call(
        &mut self,
        bus: &Sender<Command>,
        control: &MailControl<'_>,
        value: &str,
    ) -> Result<CallReply, &'static str> {
        let package = [7; 32];
        let mut entries = vec![1];
        entries.extend(protocol::open_payload(&package, false));
        let policy = PluginSessionPolicy::read(&mut entries.as_slice()).unwrap();
        let mut plugins = PluginSessions::new(&policy);
        let lease = plugins.open(package, false).unwrap().lease().unwrap();
        let mut request = Zeroizing::new(package.to_vec());
        request.extend_from_slice(lease);
        request.extend_from_slice(value.as_bytes());
        let application = Arc::from("dev.test.drafts");
        let action = Arc::from("draft");
        let mut route = PluginApplication::for_actor(bus, package, &application, &action)
            .with_registered_accounts(true);
        let caller = Caller {
            directory: &mut DirectoryAccess::Shared(&self.directory),
            session: &mut self.session,
            control,
            deadline: control.deadline(),
        };
        let mut result = None;
        plugins.call(caller, &request, false, Some(&mut route), |reply| {
            assert!(matches!(
                self.directory.try_lock(),
                Err(TryLockError::WouldBlock)
            ));
            result = Some(reply);
            Ok(())
        })?;
        Ok(result.expect("the authorized reply was delivered"))
    }
}

fn next_request(input: &queue::Receiver<Command>) -> AccountData {
    let Command::AccountData(request) = input.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!("expected a queued account call")
    };
    request
}

#[test]
fn a_password_rotation_during_evaluation_revokes_the_pending_write() {
    let stopped = AtomicBool::new(false);
    let operation = control(&stopped);
    let mut account = Account::new(&operation);
    let shared = account.directory.clone();
    let mut engine = drafts({
        let directory = shared.clone();
        let id = account.id.clone();
        let password = account.password.clone();
        move || {
            let mut owner = directory
                .try_lock()
                .expect("evaluation holds no directory lock");
            let stopped = AtomicBool::new(false);
            let control = control(&stopped);
            let mut other = owner
                .login(&id, &password, Instant::now(), &control)
                .unwrap();
            let rotation = owner
                .prepare_password_rotation(&mut other, &password, &control)
                .unwrap();
            let hash = rotation.candidate().record_hash().to_owned();
            rotation.commit(&hash, std::io::sink()).unwrap();
        }
    });
    let (bus, input) = queue::bounded(1, Default::default());
    thread::scope(|scope| {
        let client = scope.spawn(|| account.call(&bus, &operation, "save"));
        let request = next_request(&input);
        assert!(
            shared.try_lock().is_ok(),
            "the parked caller released the directory"
        );
        request.dispatch(&mut engine, &stopped);
        assert_eq!(
            client.join().unwrap().err(),
            Some("account_session_revoked")
        );
    });
    assert_eq!(
        direct(&mut engine, &account.id, "read")["revision"],
        Value::Null
    );
    assert!(shared.lock().unwrap().selection().is_ok());
}

#[test]
fn final_authorization_guards_publication_and_releases_on_cancellation() {
    let stopped = AtomicBool::new(false);
    let operation = control(&stopped);
    let mut account = Account::new(&operation);
    let shared = account.directory.clone();
    let mut engine = drafts(|| {});
    let (bus, input) = queue::bounded(1, Default::default());
    for cancel in [true, false] {
        let shutdown = AtomicBool::new(false);
        thread::scope(|scope| {
            let client = scope.spawn(|| account.call(&bus, &operation, "save"));
            let request = next_request(&input);
            let check = || request.authorize(Progress::Check);
            let publish = || {
                request.authorize(Progress::Publish)?;
                assert!(matches!(shared.try_lock(), Err(TryLockError::WouldBlock)));
                shutdown.store(cancel, Ordering::Release);
                Ok(())
            };
            let control = RequestControl::new(
                &request.stopped,
                request.deadline,
                &shutdown,
                request.deadline,
            )
            .with_data_checks(&check, &publish);
            let result = request.evaluate(&mut engine, &control);
            if cancel {
                assert!(matches!(
                    result.as_ref().unwrap().outcome(),
                    DataOutcome::Rejected {
                        code: "server_stopping"
                    }
                ));
            }
            assert!(matches!(shared.try_lock(), Err(TryLockError::WouldBlock)));
            assert!(request.progress.try_send(Progress::Finish(result)).is_ok());
            assert!(matches!(
                (cancel, client.join().unwrap()),
                (true, Ok(CallReply::Rejected)) | (false, Ok(CallReply::Committed(_)))
            ));
        });
        assert!(shared.try_lock().is_ok());
        let revision = if cancel { Value::Null } else { json!("1") };
        assert_eq!(
            direct(&mut engine, &account.id, "read")["revision"],
            revision
        );
    }
}

#[test]
fn losing_authority_after_read_suppresses_delivery_and_closes_the_session() {
    let stopped = AtomicBool::new(false);
    let operation = control(&stopped);
    let mut account = Account::new(&operation);
    let shared = account.directory.clone();
    let mut engine = drafts(|| {});
    let (bus, input) = queue::bounded(1, Default::default());
    thread::scope(|scope| {
        let client = scope.spawn(|| account.call(&bus, &operation, "read"));
        let request = next_request(&input);
        let check = || request.authorize(Progress::Check);
        let control = RequestControl::new(
            &request.stopped,
            request.deadline,
            &stopped,
            request.deadline,
        )
        .with_data_checks(&check, &|| panic!("reads cannot publish"));
        let result = request.evaluate(&mut engine, &control);
        assert!(matches!(
            result.as_ref().unwrap().outcome(),
            DataOutcome::Read { .. }
        ));
        shared.try_lock().unwrap().retire().unwrap();
        assert!(request.progress.try_send(Progress::Finish(result)).is_ok());
        assert_eq!(client.join().unwrap().err(), Some("user_directory_retired"));
        assert!(request.stopped.load(Ordering::Acquire));
    });
    assert_eq!(
        account.call(&bus, &operation, "read").err(),
        Some("account_session_closed")
    );
}

#[test]
fn a_full_queue_rejects_but_losing_the_publisher_is_unknown_and_unlocks_the_directory() {
    let stopped = AtomicBool::new(false);
    let operation = control(&stopped);
    let mut account = Account::new(&operation);
    let (bus, input) = queue::bounded(1, Default::default());
    assert!(
        bus.try_send(Command::Disconnected {
            subject: 1,
            connection: 1
        })
        .is_ok()
    );
    assert!(matches!(
        account.call(&bus, &operation, "save"),
        Ok(CallReply::Rejected)
    ));
    drop(input.try_recv().unwrap());
    thread::scope(|scope| {
        let client = scope.spawn(|| account.call(&bus, &operation, "save"));
        let request = next_request(&input);
        request.authorize(Progress::Publish).unwrap();
        drop(request);
        assert!(matches!(client.join().unwrap(), Ok(CallReply::Unknown)));
    });
    assert!(account.directory.try_lock().is_ok());
}
