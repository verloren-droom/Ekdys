//! Session revocation reaches an already-spawned real worker before delivery.
//! The checkpoint observes transport lifetime, not QuickJS CPU execution.

use super::*;
use ekdys_executor::ExecutionReport;
use std::sync::atomic::AtomicUsize;

const EVENT_KEY: &str = "00000000000000000000000000000017";

#[test]
fn positional_wss_data_cannot_bypass_actor_admission_and_valid_requests_recover() {
    let records = EncryptedRecords::new();
    let mut initial = engine(StartupAuthorization::Approved);
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        initial.approve_application(capability).unwrap();
    }
    initial
        .create_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    let server = DataServer::new(initial);
    let mut alice = DataClient::new(&server, 1);
    let before = server.metrics();
    let write = json!({"operation":"write","expected":null,"value":ALICE_ORIGINAL});
    alice
        .socket
        .send(Message::Text(
            json!([
                2,
                "data",
                1,
                alice.snapshot["revision"],
                alice.snapshot["inputRevision"],
                "record",
                write.to_string()
            ])
            .to_string()
            .into(),
        ))
        .unwrap();
    assert_eq!(
        DataClient::read(&mut alice.socket),
        json!({"version":1,"kind":"result","id":0,"status":"rejected",
            "code":"invalid_input","revision":alice.snapshot["revision"]})
    );
    assert_eq!(DataClient::read(&mut alice.socket), alice.snapshot);
    let rejected = server.metrics();
    assert_eq!(
        rejected["application_execution"],
        before["application_execution"]
    );
    assert_eq!(rejected["pipeline"]["selection_inflight_peak"], 0);
    // Reuse the unspent ID through a legal object; the malformed write neither
    // executed JS nor mutated the encrypted Store. Both reads and writes recover.
    alice.expect_read(None, None);
    assert_eq!(alice.id, 1);
    alice.expect_write(None, ALICE_ORIGINAL, "1");
    alice.expect_read(Some("1"), Some(ALICE_ORIGINAL));
    alice.close();
    server.finish();
    records.assert_encrypted();
}

struct WorkerCheckpoint {
    armed: Arc<AtomicBool>,
    entered: mpsc::Receiver<()>,
    release: mpsc::SyncSender<()>,
    completed: mpsc::Receiver<(&'static str, ExecutionReport)>,
}

fn checkpoint_engine() -> (Engine, WorkerCheckpoint) {
    let app = Package::read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/storage-js"),
    )
    .unwrap();
    assert_eq!(app.manifest().name, APPLICATION);
    let policy = crate::test_support::authorization_policy(&app, None);
    let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
        .map(PathBuf::from)
        .expect("native checks must provide the exact built worker");
    assert!(worker.is_absolute() && worker.is_file());
    let armed = Arc::new(AtomicBool::new(false));
    let pending = armed.clone();
    let (entered, entered_rx) = mpsc::sync_channel(1);
    let (release, release_rx) = mpsc::sync_channel(1);
    let release_rx = Mutex::new(release_rx);
    let (completed, completed_rx) = mpsc::sync_channel(1);
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancellation, report| {
        let request = parse_json(input).unwrap();
        let observed = (request["dataVersion"] == 1 || request["publishVersion"] == 1)
            && pending.swap(false, Ordering::AcqRel);
        let checks = AtomicUsize::new(0);
        let stop = || {
            // Pause the first exchange check. Linux's fixed POSIX launcher
            // checks both shared preparation and exclusive launch admission;
            // default-deny Darwin and other Unix use one admission check.
            // Keep independent spawn/cleanup assertions below: a change in
            // stop-check count or contention must fail visibly rather than
            // silently turn this into pre-spawn cancellation coverage.
            let exchange_check = if cfg!(all(
                target_os = "linux",
                any(target_env = "gnu", target_env = "musl")
            )) {
                4
            } else {
                3
            };
            if observed && checks.fetch_add(1, Ordering::Relaxed) == exchange_check {
                entered.send(()).unwrap();
                release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
            }
            cancellation.is_cancelled()
        };
        let result = ekdys_executor::execute(
            ekdys_executor::WorkerCommand::new(&worker),
            source,
            input,
            Duration::from_secs(1),
            &stop,
            report,
        );
        if observed {
            let code = result
                .as_ref()
                .expect_err("revoked worker succeeded")
                .code();
            completed.send((code, *report)).unwrap();
        }
        result.map_err(crate::ServerError::from)
    });
    let engine = Engine::new(
        app,
        None,
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
        policy,
        StartupAuthorization::Approved,
    )
    .unwrap();
    (
        engine,
        WorkerCheckpoint {
            armed,
            entered: entered_rx,
            release,
            completed: completed_rx,
        },
    )
}

fn send_without_reading(client: &mut DataClient, mut request: Value) {
    client.id += 1;
    request["version"] = json!(1);
    request["id"] = json!(client.id);
    request["revision"] = client.snapshot["revision"].clone();
    request["inputRevision"] = client.snapshot["inputRevision"].clone();
    request["action"] = json!("record");
    client
        .socket
        .send(Message::Text(request.to_string().into()))
        .unwrap();
}

fn event_request(client: &mut DataClient, operation: &str, value: Option<&str>) -> Value {
    let mut request = json!({"kind":"event","operation":operation,"key":EVENT_KEY});
    if let Some(value) = value {
        request["value"] = json!(value);
        send_without_reading(client, request);
    } else {
        client.id += 1;
        request["version"] = json!(1);
        request["id"] = json!(client.id);
        client
            .socket
            .send(Message::Text(request.to_string().into()))
            .unwrap();
    }
    let result = DataClient::read(&mut client.socket);
    assert_eq!(result["kind"], "event_result");
    assert_eq!(result["id"], client.id);
    assert_eq!(result["key"], EVENT_KEY);
    result
}

fn await_released_session(server: &DataServer) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if server.fixture.shared.sessions.lock().unwrap().slots[0]
            .active
            .is_none()
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "revoked session lease stayed active"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn authenticated_wss_revocation_cancels_spawned_record_and_event_workers_then_new_sessions_recover()
{
    let records = EncryptedRecords::new();
    let (mut initial, checkpoint) = checkpoint_engine();
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        initial.approve_application(capability).unwrap();
    }
    initial
        .create_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    let revision = initial.revision();
    let input_revision = initial.input_revision();
    let mut server = DataServer::new(initial);
    let session_control = SessionControl::new(server.fixture.shared.sessions.clone());
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    alice.expect_write(None, ALICE_ORIGINAL, "1");
    bob.expect_write(None, BOB_VALUE, "2");
    let event_value = json!({"topic":"notice","payload":{"text":ALICE_UPDATED}}).to_string();

    for event in [false, true] {
        checkpoint.armed.store(true, Ordering::Release);
        let request = if event {
            json!({"kind":"event","operation":"publish","key":EVENT_KEY,"value":event_value})
        } else {
            json!({"kind":"data","value":json!({"operation":"write","expected":"1","value":ALICE_UPDATED}).to_string()})
        };
        send_without_reading(&mut alice, request);
        checkpoint
            .entered
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        session_control.revoke("subject:1").unwrap();
        checkpoint.release.send(()).unwrap();
        let (code, report) = checkpoint
            .completed
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert_eq!(code, "worker_cancelled");
        assert!(report.spawn_finished_us.is_some(), "{report:?}");
        assert!(report.cleanup_finished_us.is_some(), "{report:?}");
        assert!(report.response_complete_us.is_none());
        // Revocation terminates the real connection. There is no complete
        // committed receipt to infer from its termination or request floor.
        assert!(alice.socket.read().is_err());
        let floor = alice.id;
        drop(alice);
        await_released_session(&server);
        alice = DataClient::new(&server, 1);
        assert_eq!(alice.id, floor);
        assert_eq!(alice.snapshot["revision"], revision);
        assert_eq!(alice.snapshot["inputRevision"], input_revision);
        alice.expect_read(Some("1"), Some(ALICE_ORIGINAL));
        bob.expect_read(Some("2"), Some(BOB_VALUE));
        let missing = event_request(&mut alice, "lookup", None);
        assert_eq!(missing["status"], "missing");
    }

    // The stopped calls consumed no record revision or event quota. A fresh
    // authorized call can still make each intended change exactly once.
    alice.expect_write(Some("1"), ALICE_RECOVERED, "2");
    let published = event_request(&mut alice, "publish", Some(&event_value));
    assert_eq!(published["status"], "committed");
    assert_eq!(published["duplicate"], false);
    let found = event_request(&mut alice, "lookup", None);
    assert_eq!(found["status"], "found");
    assert_eq!(found["payload"], json!({"text":ALICE_UPDATED}));
    alice.expect_read(Some("2"), Some(ALICE_RECOVERED));
    bob.expect_read(Some("2"), Some(BOB_VALUE));
    let metrics = server.metrics();
    assert_eq!(metrics["accepted"], 0);
    assert_eq!(metrics["pipeline"]["fanout"]["count"], 0);
    assert_eq!(metrics["rejected"], 2);
    alice.close();
    bob.close();

    server.fixture.shutdown.store(true, Ordering::Release);
    assert_eq!(server.actor.take().unwrap().join().unwrap(), Ok(()));
    assert_eq!(server.fixture.owner.take().unwrap().join().unwrap(), Ok(()));
    for metrics in [
        server.fixture.actor_metrics.snapshot(),
        server.fixture.shared.outbound_metrics.snapshot(),
    ] {
        assert_eq!(metrics.active_queues, 0);
        assert_eq!(metrics.depth, 0);
        assert_eq!(metrics.enqueued, metrics.dequeued + metrics.discarded);
    }
    let network = server.fixture.shared.metrics.snapshot();
    assert_eq!(network.tls_failed, 0);
    assert_eq!(network.data_write_failed, 0);
    assert_eq!(network.input_queue_full, 0);
    assert_eq!(network.input_queue_disconnected, 0);
    // The original aggregate connection_failed can count a terminal read
    // interrupted by revocation. It does not classify that expected stop and
    // is not interpreted here as a packet-loss or transport-correctness metric.
    records.assert_encrypted();
}
