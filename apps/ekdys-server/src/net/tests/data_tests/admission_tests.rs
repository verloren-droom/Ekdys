//! Two individually legal senders must not cancel accepted publications when
//! their combined backlog fills the shared mailbox. Real TLS, workers and Store.

use super::*;
use std::sync::{Condvar, atomic::AtomicUsize};

const KEY: &str = "00000000000000000000000000000031";
const TEXT: &str = "synthetic publication retained through shared backpressure";

struct Release(Arc<(Mutex<bool>, Condvar)>);

impl Release {
    fn open(&self) {
        let (released, ready) = &*self.0;
        *released.lock().unwrap() = true;
        ready.notify_all();
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        self.open();
    }
}

fn paused_publications() -> (
    Engine,
    Release,
    mpsc::Receiver<()>,
    mpsc::Receiver<ekdys_executor::ExecutionReport>,
) {
    let app = Package::read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/storage-js"),
    )
    .unwrap();
    let policy = crate::test_support::authorization_policy(&app, None);
    let worker = PathBuf::from(std::env::var_os("EKDYS_STORAGE_TEST_WORKER").unwrap());
    assert!(worker.is_absolute() && worker.is_file());
    let release = Release(Arc::new((Mutex::new(false), Condvar::new())));
    let gate = release.0.clone();
    let (entered, entries) = mpsc::sync_channel(2);
    let (completed, reports) = mpsc::sync_channel(2);
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancellation, report| {
        let publication = parse_json(input).unwrap()["publishVersion"] == 1;
        let checks = AtomicUsize::new(0);
        let stop = || {
            if publication && checks.fetch_add(1, Ordering::Relaxed) == 3 {
                entered.send(()).unwrap();
                let (released, ready) = &*gate;
                let (released, _) = ready
                    .wait_timeout_while(
                        released.lock().unwrap(),
                        Duration::from_secs(1),
                        |released| !*released,
                    )
                    .unwrap();
                assert!(
                    *released,
                    "publication checkpoint was not released within its original budget"
                );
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
        if publication {
            completed.send(*report).unwrap();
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
    (engine, release, entries, reports)
}

fn send(client: &mut DataClient, publish: bool) {
    client.id += 1;
    let mut request = json!({"version":1,"kind":"event","id":client.id,
        "operation":"lookup","key":KEY});
    if publish {
        request["operation"] = json!("publish");
        request["revision"] = client.snapshot["revision"].clone();
        request["inputRevision"] = client.snapshot["inputRevision"].clone();
        request["action"] = json!("record");
        request["value"] = json!(json!({"topic":"notice","payload":{"text":TEXT}}).to_string());
    }
    client
        .socket
        .send(Message::Text(request.to_string().into()))
        .unwrap();
}

fn found(id: u64) -> Value {
    json!({"version":1,"kind":"event_result","id":id,"key":KEY,
        "status":"found","topic":"notice","payload":{"text":TEXT}})
}

#[test]
fn shared_backpressure_preserves_both_first_publications_and_fresh_owner_recovery() {
    let records = EncryptedRecords::new();
    let (mut initial, release, entries, reports) = paused_publications();
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        initial.approve_application(capability).unwrap();
    }
    initial
        .create_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    // The barrier deliberately holds both selectors, even on one-CPU CI hosts.
    let server = DataServer::new(crate::actor::Application {
        selection_workers: std::num::NonZeroU32::new(2).unwrap(),
        ..initial.into()
    });
    // Drop this guard before server teardown even if a later assertion unwinds.
    let release = release;
    let mut clients = [DataClient::new(&server, 1), DataClient::new(&server, 2)];
    for client in &mut clients {
        send(client, true);
        entries.recv_timeout(Duration::from_secs(1)).unwrap();
    }
    // 20 messages each stays below the unchanged 32/s individual limit, while
    // 38 subsequent reads exceed the unchanged shared mailbox capacity of 32.
    for _ in 1..20 {
        for client in &mut clients {
            send(client, false);
        }
    }
    let deadline = Instant::now() + Duration::from_millis(750);
    while server.fixture.shared.metrics.snapshot().input_backpressure == 0 {
        assert!(
            Instant::now() < deadline,
            "combined backlog never reached bounded admission"
        );
        assert_eq!(server.fixture.shared.metrics.snapshot().input_queue_full, 0);
        thread::sleep(Duration::from_millis(1));
    }
    assert!(server.fixture.actor_metrics.snapshot().depth <= 32);
    assert_eq!(server.fixture.actor_metrics.snapshot().full, 0);
    for slot in &server.fixture.shared.sessions.lock().unwrap().slots {
        assert!(!slot.active.as_ref().unwrap().1.load(Ordering::Acquire));
    }
    thread::scope(|scope| {
        let readers: Vec<_> = clients
            .into_iter()
            .map(|mut client| {
                scope.spawn(move || {
                    assert_eq!(
                        DataClient::read(&mut client.socket),
                        json!({"version":1,
                "kind":"event_result","id":1,"key":KEY,"status":"committed","duplicate":false})
                    );
                    for id in 2..=20 {
                        assert_eq!(DataClient::read(&mut client.socket), found(id));
                    }
                    client.close();
                })
            })
            .collect();
        release.open();
        for reader in readers {
            reader.join().unwrap();
        }
    });
    for _ in 0..2 {
        let report = reports.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(report.spawn_finished_us.is_some());
        assert!(report.response_complete_us.is_some());
        assert!(report.cleanup_finished_us.is_some());
    }
    let network = server.fixture.shared.metrics.snapshot();
    assert_eq!((network.input_received, network.input_enqueued), (40, 40));
    assert_eq!(network.message_rate_rejected, 0);
    assert_eq!(server.fixture.actor_metrics.snapshot().full, 0);
    server.finish();
    let mut reopened = engine(StartupAuthorization::Approved);
    reopened
        .open_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    reopened
        .approve_application(Capability::StorageRead)
        .unwrap();
    let fresh = DataServer::new(reopened);
    for subject in [1, 2] {
        let mut client = DataClient::new(&fresh, subject);
        send(&mut client, false);
        assert_eq!(DataClient::read(&mut client.socket), found(client.id));
        client.close();
    }
    fresh.finish();
    records.assert_encrypted();
}
