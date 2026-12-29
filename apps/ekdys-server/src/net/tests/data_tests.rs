//! Real authenticated WSS requests through the actor, admitted JS and SQLCipher.

use super::*;
use crate::{
    actor::{Control, ControlAction},
    engine::{Engine, Evaluation, StartupAuthorization},
};
use ekdys_core::{Capability, parse_json};
use ekdys_package::Package;
use ekdys_storage::{Context, DataKey, Limits, SealedKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{atomic::AtomicU64, mpsc},
};
use zeroize::Zeroizing;

mod admission_tests;
mod copy_resource_tests;
mod initialization_tests;
mod load_tests;
mod publication_tests;
mod range_tests;
mod request_lifecycle_tests;
mod upload_tests;

const APPLICATION: &str = "dev.ekdys.storage-reference";
const ALICE_ORIGINAL: &str = "synthetic Alice record before update";
const ALICE_UPDATED: &str = "synthetic Alice record after update";
const ALICE_RECOVERED: &str = "synthetic Alice record after renewed approval";
const BOB_VALUE: &str = "synthetic Bob record remains independent";
static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct EncryptedRecords {
    directory: PathBuf,
    root: Zeroizing<[u8; 32]>,
    context: Context,
    sealed: SealedKey,
}

impl EncryptedRecords {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "ekdys-wss-data-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed),
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let mut root = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(root.as_mut()).unwrap();
        let context = Context::new(
            [0x73; 16],
            APPLICATION,
            "subject:reference",
            Limits::new(4, 262_144).unwrap(),
        )
        .unwrap();
        let sealed = SealedKey::generate(Zeroizing::new(*root), &context, 1).unwrap();
        Self {
            directory,
            root,
            context,
            sealed,
        }
    }

    fn path(&self) -> PathBuf {
        self.directory.join("records.db")
    }

    fn key(&self) -> DataKey {
        SealedKey::open(
            self.sealed.as_bytes(),
            &self.sealed.hash(),
            Zeroizing::new(*self.root),
            &self.context,
            1,
        )
        .unwrap()
    }

    fn assert_encrypted(&self) {
        let mut count = 0;
        for item in fs::read_dir(&self.directory).unwrap() {
            let path = item.unwrap().path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            assert!(metadata.is_file());
            assert_eq!(metadata.mode() & 0o777, 0o600);
            assert_eq!(metadata.nlink(), 1);
            let bytes = fs::read(path).unwrap();
            assert!(!bytes.starts_with(b"SQLite format 3\0"));
            for protected in [
                ALICE_ORIGINAL.as_bytes(),
                ALICE_UPDATED.as_bytes(),
                ALICE_RECOVERED.as_bytes(),
                BOB_VALUE.as_bytes(),
                self.root.as_slice(),
            ] {
                assert!(
                    !bytes.windows(protected.len()).any(|part| part == protected),
                    "wss_data_plaintext_persisted"
                );
            }
            count += 1;
        }
        assert!(count > 0);
    }
}

impl Drop for EncryptedRecords {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory)
            .expect("remove only this test's owned encrypted database directory");
    }
}

fn engine(startup: StartupAuthorization) -> Engine {
    let app = Package::read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/storage-js"),
    )
    .unwrap();
    assert_eq!(app.manifest().name, APPLICATION);
    let policy = crate::test_support::authorization_policy(&app, None);
    let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
        .map(PathBuf::from)
        .expect("native storage checks must provide their exact built worker executable");
    assert!(worker.is_absolute() && worker.is_file());
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancellation, report| {
        let result = ekdys_executor::execute(
            ekdys_executor::WorkerCommand::new(&worker),
            source,
            input,
            Duration::from_secs(1),
            cancellation,
            report,
        );
        if let Err(error) = result.as_ref() {
            println!(
                "protected_data_worker_failure {}",
                json!({"code":error.code(),"report":report})
            );
        }
        result.map_err(crate::ServerError::from)
    });
    Engine::new(
        app,
        None,
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
        policy,
        startup,
    )
    .unwrap()
}

/// Actor owns Engine and Store; the fixture owns Net and all I/O threads.
/// On both success and unwind the actor closes storage before Fixture is dropped.
struct DataServer {
    fixture: Fixture,
    control: crate::actor::ControlSender,
    actor: Option<JoinHandle<Result<(), &'static str>>>,
}

impl DataServer {
    fn new(application: impl Into<crate::actor::Application>) -> Self {
        let application = application.into();
        let mut fixture = Fixture::new();
        let (_, unused) = bounded(1, QueueMetrics::default());
        let input = std::mem::replace(&mut fixture.commands, unused);
        let (control, commands) = crate::actor::control_channel(8, &input);
        let shutdown = fixture.shutdown.clone();
        let actor_metrics = fixture.actor_metrics.clone();
        let outbound_metrics = fixture.shared.outbound_metrics.clone();
        let network_metrics = fixture.shared.metrics.clone();
        let actor = thread::spawn(move || {
            crate::actor::run(
                application,
                input,
                commands,
                shutdown,
                actor_metrics,
                outbound_metrics,
                network_metrics,
            )
        });
        Self {
            fixture,
            control,
            actor: Some(actor),
        }
    }

    fn action(&self, action: ControlAction) -> String {
        let (request, response) = Control::new(action, Instant::now() + Duration::from_secs(3));
        assert!(self.control.try_send(request).is_ok());
        response.wait().unwrap()
    }

    fn command(&self, command: &str) -> String {
        self.action(ControlAction::Command(command.into()))
    }

    fn metrics(&self) -> Value {
        parse_json(&self.command("metrics")).unwrap()
    }

    fn finish(self) {
        self.finish_with_connection_failures(0);
    }

    fn finish_with_connection_failures(self, connection_failures: u64) {
        let network = self.shutdown();
        assert_eq!(network.tls_failed, 0);
        assert_eq!(network.connection_failed, connection_failures);
        assert_eq!(network.data_write_failed, 0);
        assert_eq!(network.input_queue_full, 0);
        assert_eq!(network.input_queue_disconnected, 0);
    }

    /// Join every resource owner before callers evaluate workload counters.
    /// Mixed-load recovery retains those failures while opening a fresh owner.
    fn shutdown(mut self) -> super::super::metrics::Snapshot {
        self.fixture.shutdown.store(true, Ordering::Release);
        assert_eq!(self.actor.take().unwrap().join().unwrap(), Ok(()));
        assert_eq!(self.fixture.owner.take().unwrap().join().unwrap(), Ok(()));
        for metrics in [
            self.fixture.actor_metrics.snapshot(),
            self.fixture.shared.outbound_metrics.snapshot(),
        ] {
            assert_eq!(metrics.active_queues, 0);
            assert_eq!(metrics.depth, 0);
            assert_eq!(metrics.enqueued, metrics.dequeued + metrics.discarded);
        }
        self.fixture.shared.metrics.snapshot()
    }
}

impl Drop for DataServer {
    fn drop(&mut self) {
        self.fixture.shutdown.store(true, Ordering::Release);
        if let Some(actor) = self.actor.take() {
            let result = actor.join();
            if !thread::panicking() {
                assert_eq!(result.unwrap(), Ok(()));
            }
        }
    }
}

struct DataClient {
    socket: tungstenite::WebSocket<StreamOwned<ClientConnection, TcpStream>>,
    snapshot: Value,
    id: u64,
}

impl DataClient {
    fn new(server: &DataServer, subject: u8) -> Self {
        let cookie = server.fixture.login_subject(subject);
        let mut socket = server.fixture.websocket(&cookie);
        let snapshot = Self::read(&mut socket);
        assert_eq!(snapshot["kind"], "snapshot");
        assert_eq!(snapshot["view"]["input"]["id"], "record");
        let id = snapshot["requestFloor"].as_u64().unwrap();
        Self {
            socket,
            snapshot,
            id,
        }
    }

    fn read(
        socket: &mut tungstenite::WebSocket<StreamOwned<ClientConnection, TcpStream>>,
    ) -> Value {
        parse_json(&socket.read().unwrap().into_text().unwrap()).unwrap()
    }

    fn request(&mut self, operation: Value) -> Value {
        self.request_with_size(operation).0
    }

    fn request_with_size(&mut self, operation: Value) -> (Value, usize) {
        self.id += 1;
        self.socket
            .send(Message::Text(
                json!({
                    "version":1,"kind":"data","id":self.id,
                    "revision":self.snapshot["revision"],
                    "inputRevision":self.snapshot["inputRevision"],
                    "action":"record","value":operation.to_string(),
                })
                .to_string()
                .into(),
            ))
            .unwrap();
        let text = self.socket.read().unwrap().into_text().unwrap();
        let size = text.len();
        let result = parse_json(&text).unwrap();
        assert_eq!(result["kind"], "data_result");
        assert_eq!(result["id"], self.id);
        assert_ne!(result["code"], "memory_accepted");
        (result, size)
    }

    fn expect_read(&mut self, revision: Option<&str>, value: Option<&str>) {
        let result = self.request(json!({"operation":"read"}));
        assert_eq!(
            result,
            json!({"version":1,"kind":"data_result","id":self.id,"status":"read",
                   "operation":"read","revision":revision,"value":value})
        );
    }

    fn expect_write(&mut self, expected: Option<&str>, value: &str, revision: &str) {
        let result = self.request(json!({"operation":"write","expected":expected,"value":value}));
        assert_eq!(
            result,
            json!({"version":1,"kind":"data_result","id":self.id,"status":"committed",
                   "operation":"write","revision":revision,"value":null})
        );
    }

    fn expect_rejected(&mut self, operation: Value, code: &str) {
        let result = self.request(operation);
        assert_eq!(
            result,
            json!({"version":1,"kind":"data_result","id":self.id,"status":"rejected","code":code})
        );
    }

    fn close(mut self) {
        self.socket.close(None).unwrap();
        assert!(matches!(self.socket.read(), Ok(Message::Close(None))));
    }
}

#[test]
fn authenticated_wss_data_commits_are_private_authorized_and_survive_a_fresh_owner() {
    let records = EncryptedRecords::new();
    let mut initial = engine(StartupAuthorization::Approved);
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        initial.approve_application(capability).unwrap();
    }
    initial
        .create_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    let revision = initial.revision();
    let input_revision = initial.input_revision();
    let server = DataServer::new(initial);
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    assert_eq!(alice.snapshot["revision"], revision);
    assert_eq!(alice.snapshot["inputRevision"], input_revision);
    assert_eq!(alice.snapshot, bob.snapshot);
    alice.expect_read(None, None);
    alice.expect_write(None, ALICE_ORIGINAL, "1");
    alice.expect_write(Some("1"), ALICE_UPDATED, "2");
    alice.expect_rejected(
        json!({"operation":"write","expected":"1","value":ALICE_ORIGINAL}),
        "storage_revision_conflict",
    );
    alice.expect_read(Some("2"), Some(ALICE_UPDATED));
    // A broadcast snapshot or Alice's private result would be the next frame on
    // Bob's already-connected socket and would fail this exact response check.
    bob.expect_read(None, None);
    bob.expect_write(None, BOB_VALUE, "3");
    bob.expect_read(Some("3"), Some(BOB_VALUE));
    alice.expect_read(Some("2"), Some(ALICE_UPDATED));
    assert_eq!(
        server.action(ControlAction::RevokeApplication(Capability::StorageWrite)),
        "control_ok"
    );
    alice.expect_rejected(
        json!({"operation":"write","expected":"2","value":ALICE_RECOVERED}),
        "permission_denied",
    );
    bob.expect_read(Some("3"), Some(BOB_VALUE));
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );
    alice.expect_write(Some("2"), ALICE_RECOVERED, "3");
    alice.expect_read(Some("3"), Some(ALICE_RECOVERED));
    bob.expect_read(Some("3"), Some(BOB_VALUE));
    let metrics = server.metrics();
    assert_eq!(metrics["accepted"], 0);
    assert_eq!(metrics["pipeline"]["fanout"]["count"], 0);
    bob.close();
    alice.close();
    // Reconnecting observes the unchanged event revisions and the consumed data
    // request floor, while the server still owns the same encrypted database.
    let reconnected = DataClient::new(&server, 1);
    assert_eq!(reconnected.snapshot["revision"], revision);
    assert_eq!(reconnected.snapshot["inputRevision"], input_revision);
    assert_eq!(reconnected.id, 9);
    reconnected.close();
    server.finish();
    records.assert_encrypted();

    let mut reopened = engine(StartupAuthorization::AwaitingConsent);
    reopened
        .open_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    let server = DataServer::new(reopened);
    assert_eq!(
        server.command("start app"),
        "control_rejected permission_denied"
    );
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    assert_eq!(server.command("start app"), "control_ok");
    let mut alice = DataClient::new(&server, 1);
    alice.expect_rejected(json!({"operation":"read"}), "permission_denied");
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageRead)),
        "control_ok"
    );
    alice.expect_read(Some("3"), Some(ALICE_RECOVERED));
    alice.expect_rejected(
        json!({"operation":"write","expected":"3","value":ALICE_UPDATED}),
        "permission_denied",
    );
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );
    alice.expect_write(Some("3"), ALICE_UPDATED, "4");
    let mut bob = DataClient::new(&server, 2);
    bob.expect_read(Some("3"), Some(BOB_VALUE));
    assert_eq!(server.metrics()["accepted"], 0);
    alice.close();
    bob.close();
    server.finish();
    records.assert_encrypted();
}
