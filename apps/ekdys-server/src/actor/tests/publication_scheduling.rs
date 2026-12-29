//! Real actor/SQLCipher journeys gate only the pure publication selector.

use super::*;
use crate::engine::{DispatchResult, Evaluation, RequestControl};
use ekdys_storage::{Context, DataKey, Limits, SealedKey};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::{
        atomic::AtomicU64,
        mpsc::{Receiver, RecvTimeoutError},
    },
};
use zeroize::Zeroizing;

const APPLICATION: &str = "dev.test.publication";
const KEY: &str = "1234567890abcdef1234567890abcdef";
static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    directory: PathBuf,
    root: Zeroizing<[u8; 32]>,
    sealed: SealedKey,
    context: Context,
}

impl Fixture {
    fn new(records: u32) -> Self {
        let mut root = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(root.as_mut()).unwrap();
        let context = Context::new(
            [0x75; 16],
            APPLICATION,
            "publication:actor",
            Limits::new(records, 262_144).unwrap(),
        )
        .unwrap();
        let sealed = SealedKey::generate(Zeroizing::new(*root), &context, 1).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "ekdys-publication-actor-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed),
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        Self {
            directory,
            root,
            sealed,
            context,
        }
    }

    fn database(&self) -> PathBuf {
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
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).expect("remove only the owned publication fixture");
    }
}

fn engine(evaluate: Arc<Evaluation>) -> Engine {
    let manifest = json!({"formatVersion":1,"name":APPLICATION,"version":"0.1.1",
    "apiVersion":1,"target":"server","main":"plugin.js",
    "permissions":[
        {"capability":"host.app.handle","scope":"self","purpose":"Synthetic selector","required":true},
        {"capability":"host.storage.read","scope":"self","purpose":"Confirm synthetic events","required":false},
        {"capability":"host.storage.write","scope":"self","purpose":"Publish synthetic events","required":false}
    ]});
    let mut engine = crate::test_support::engine(
        admitted_package(&manifest.to_string(), "synthetic publication selector"),
        None,
        Duration::from_secs(60),
        evaluate,
        ["subject:1", "subject:2", "subject:3"].map(str::to_owned),
    )
    .unwrap();
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        engine.approve_application(capability).unwrap();
    }
    engine
}

fn application_output() -> String {
    json!({"eventVersion":1,"state":{},"view":{"inputBinding":"declaration","text":"Publication fixture",
        "input":{"id":"append","label":"Append","maxBytes":512},"items":[]},"events":[]})
    .to_string()
}

struct Completed {
    active: Arc<AtomicUsize>,
    finished: SyncSender<(u8, u64)>,
    request: (u8, u64),
}

impl Drop for Completed {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
        let _ = self.finished.try_send(self.request);
    }
}

struct Gates {
    release: [SyncSender<()>; 3],
    entered: Receiver<(u8, u64)>,
    finished: Receiver<(u8, u64)>,
    cancelled: Receiver<(u8, u64)>,
    threads: Receiver<(u8, u64, thread::ThreadId)>,
    active: Arc<AtomicUsize>,
}

impl Gates {
    fn entered(&self, subject: u8, id: u64) {
        assert_eq!(self.entered.recv_timeout(WAIT), Ok((subject, id)));
    }

    fn release(&self, subject: u8, id: u64) {
        self.release[usize::from(subject - 1)].try_send(()).unwrap();
        assert_eq!(self.finished.recv_timeout(WAIT), Ok((subject, id)));
    }

    fn thread(&self, subject: u8, id: u64) -> thread::ThreadId {
        let (actual_subject, actual_id, thread) = self.threads.recv_timeout(WAIT).unwrap();
        assert_eq!((actual_subject, actual_id), (subject, id));
        thread
    }
}

impl Drop for Gates {
    fn drop(&mut self) {
        // Declared after the actor: release the evaluators before its Drop joins.
        for release in &self.release {
            let _ = release.try_send(());
        }
    }
}

fn start(fixture: &Fixture) -> (RunningActor, Gates) {
    start_with_workers(fixture, 2)
}

fn start_with_workers(fixture: &Fixture, workers: u32) -> (RunningActor, Gates) {
    let [(tx1, rx1), (tx2, rx2), (tx3, rx3)] = std::array::from_fn(|_| mpsc::sync_channel(1));
    let gates = [rx1, rx2, rx3].map(Mutex::new);
    let (entered, entries) = mpsc::sync_channel(8);
    let (finished, completions) = mpsc::sync_channel(8);
    let (cancelled, cancellations) = mpsc::sync_channel(8);
    let (threads, identities) = mpsc::sync_channel(8);
    let active = Arc::new(AtomicUsize::new(0));
    let executing = active.clone();
    let mut engine = engine(Arc::new(move |_, raw, signal, _| {
        let input = parse_json(raw).unwrap();
        if input["publishVersion"] != 1 {
            return Ok(application_output());
        }
        let subject = match input["request"]["source"].as_str().unwrap() {
            "subject:1" => 1_u8,
            "subject:2" => 2_u8,
            "subject:3" => 3_u8,
            _ => panic!("publication lost its authenticated subject"),
        };
        // The production selector receives the declared value, never a test hook.
        let id = input["request"]["value"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        executing.fetch_add(1, Ordering::SeqCst);
        let _completed = Completed {
            active: executing.clone(),
            finished: finished.clone(),
            request: (subject, id),
        };
        threads
            .try_send((subject, id, thread::current().id()))
            .unwrap();
        entered.try_send((subject, id)).unwrap();
        let gate = gates[usize::from(subject - 1)].lock().unwrap();
        let deadline = Instant::now() + WAIT;
        let mut observed_stop = false;
        loop {
            if signal.is_cancelled() && !observed_stop {
                cancelled.try_send((subject, id)).unwrap();
                observed_stop = true;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("fixture_publication_gate_timeout".into());
            }
            match gate.recv_timeout(remaining.min(Duration::from_millis(5))) {
                Ok(()) => break,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("fixture_publication_gate_disconnected".into());
                }
            }
        }
        // Return valid output even after cancellation: final product checks
        // must reject the old work after revoke/reapprove, before touching Store.
        Ok(json!({"publishVersion":1,"topic":"updated",
            "payload":{"value":input["request"]["value"]}})
        .to_string())
    }));
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    (
        RunningActor::new(
            Application {
                selection_workers: std::num::NonZeroU32::new(workers).unwrap(),
                ..engine.into()
            },
            tx1.clone(),
        ),
        Gates {
            release: [tx1, tx2, tx3],
            entered: entries,
            finished: completions,
            cancelled: cancellations,
            threads: identities,
            active,
        },
    )
}

fn publication(subject: u8, id: u64, publish: bool) -> Command {
    let mut request = json!({"version":1,"kind":"event","id":id,
        "operation":"lookup","key":KEY});
    if publish {
        request["operation"] = json!("publish");
        request["revision"] = json!(1);
        request["inputRevision"] = json!(1);
        request["action"] = json!("append");
        request["value"] = json!(id.to_string());
    }
    Command::Input {
        subject,
        connection: 1,
        deadline: Instant::now() + Duration::from_secs(1),
        text: request.to_string().into(),
    }
}

fn assert_result(messages: &QueueReceiver<Zeroizing<String>>, id: u64, outcome: Value) {
    let mut expected = json!({"version":1,"kind":"event_result","id":id,"key":KEY});
    expected
        .as_object_mut()
        .unwrap()
        .extend(outcome.as_object().unwrap().clone());
    assert_eq!(receive(messages), expected);
}

fn assert_recovered(fixture: &Fixture, expected: [Option<&str>; 2]) {
    let mut fresh = engine(Arc::new(|_, raw, _, _| {
        assert_ne!(parse_json(raw).unwrap()["publishVersion"], 1);
        Ok(application_output())
    }));
    fresh
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let closed = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    for (subject, expected) in ["subject:1", "subject:2"].into_iter().zip(expected) {
        let control = RequestControl::new(
            &closed,
            Instant::now() + WAIT,
            &shutdown,
            Instant::now() + Duration::from_secs(1),
        );
        let raw = json!({"version":1,"kind":"event","id":1,"operation":"lookup","key":KEY});
        let DispatchResult::Publication(result) = fresh
            .dispatch_connected(subject, &raw.to_string(), &control)
            .unwrap()
        else {
            panic!("publication recovery entered another dispatch domain")
        };
        let result = serde_json::to_value(result).unwrap();
        match expected {
            Some(value) => {
                assert_eq!(result["status"], "found");
                assert_eq!(result["payload"], json!({"value":value}));
            }
            None => assert_eq!(result["status"], "missing"),
        }
    }
    fresh.close_storage().unwrap();
    assert!(
        !fs::read(fixture.database())
            .unwrap()
            .starts_with(b"SQLite format 3\0")
    );
}

#[test]
fn selection_budget_scales_to_the_roster_and_preserves_admission_order() {
    for workers in [1, 3, u32::MAX] {
        let fixture = Fixture::new(1);
        let (mut actor, gates) = start_with_workers(&fixture, workers);
        let readers = [1, 2, 3].map(|subject| {
            let (reader, _) = actor.connect(subject, 1);
            assert_eq!(receive(&reader)["kind"], "snapshot");
            reader
        });
        for subject in 1..=3 {
            actor.send(publication(subject, 1, true));
            if subject == 1 || workers > 1 {
                gates.entered(subject, 1);
            }
        }
        if workers == 1 {
            // The only store slot is consumed before the second preflight.
            assert_eq!(gates.active.load(Ordering::SeqCst), 1);
            gates.release(1, 1);
        } else {
            assert_eq!(gates.active.load(Ordering::SeqCst), 3);
            gates.release(3, 1);
            gates.release(2, 1);
            assert!(readers.iter().all(|reader| reader.try_recv().is_err()));
            gates.release(1, 1);
        }
        assert_result(
            &readers[0],
            1,
            json!({"status":"committed","duplicate":false}),
        );
        for reader in &readers[1..] {
            assert_result(
                reader,
                1,
                json!({"status":"rejected","code":"storage_quota_exceeded"}),
            );
        }
        assert_eq!(
            actor.metrics()["pipeline"]["selection_inflight_peak"],
            workers.min(3)
        );
        actor.stop();
        assert_eq!(gates.active.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn publication_selectors_overlap_but_the_first_admission_keeps_the_only_store_slot() {
    let fixture = Fixture::new(1);
    let (mut actor, gates) = start(&fixture);
    let (first, _) = actor.connect(1, 1);
    let (second, _) = actor.connect(2, 1);
    assert_eq!(receive(&first)["kind"], "snapshot");
    assert_eq!(receive(&second)["kind"], "snapshot");
    actor.send(publication(1, 1, true));
    gates.entered(1, 1);
    actor.send(publication(2, 1, true));
    // The old synchronous actor cannot reach this independent second gate.
    gates.entered(2, 1);
    assert_eq!(gates.active.load(Ordering::SeqCst), 2);
    gates.release(2, 1);
    let held = actor.metrics();
    assert_eq!(held["pipeline"]["selection_inflight_peak"], 2);
    assert_eq!(first.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(second.try_recv(), Err(TryRecvError::Empty));
    gates.release(1, 1);
    // A reversed Store finish order consumes this one shared quota slot for
    // subject 2 instead. The final outcomes prove FIFO without a timing window.
    assert_result(&first, 1, json!({"status":"committed","duplicate":false}));
    assert_result(
        &second,
        1,
        json!({"status":"rejected","code":"storage_quota_exceeded"}),
    );
    actor.stop();
    assert_eq!(gates.active.load(Ordering::SeqCst), 0);
    assert_recovered(&fixture, [Some("1"), None]);
}

#[test]
fn publication_revoke_reapprove_reuses_calculation_threads_and_fresh_requests_recover() {
    let fixture = Fixture::new(2);
    let (mut actor, gates) = start(&fixture);
    let (first, _) = actor.connect(1, 1);
    let (second, _) = actor.connect(2, 1);
    assert_eq!(receive(&first)["kind"], "snapshot");
    assert_eq!(receive(&second)["kind"], "snapshot");
    for subject in 1..=2 {
        actor.send(publication(subject, 1, true));
        gates.entered(subject, 1);
    }
    let original_threads = [gates.thread(1, 1), gates.thread(2, 1)];
    assert_ne!(original_threads[0], original_threads[1]);
    assert_eq!(actor.metrics()["pipeline"]["selection_inflight_peak"], 2);
    assert_eq!(
        actor.control_action(ControlAction::RevokeApplication(Capability::StorageWrite)),
        "control_ok"
    );
    assert_eq!(
        actor.control_action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );
    let mut cancelled = [
        gates.cancelled.recv_timeout(WAIT).unwrap(),
        gates.cancelled.recv_timeout(WAIT).unwrap(),
    ];
    cancelled.sort_unstable();
    assert_eq!(cancelled, [(1, 1), (2, 1)]);
    gates.release(2, 1);
    gates.release(1, 1);
    for messages in [&first, &second] {
        assert_result(
            messages,
            1,
            json!({"status":"rejected","code":"worker_cancelled"}),
        );
    }
    assert_eq!(gates.active.load(Ordering::SeqCst), 0);
    for (subject, messages) in [(1, &first), (2, &second)] {
        actor.send(publication(subject, 2, false));
        assert_result(messages, 2, json!({"status":"missing"}));
    }
    for subject in 1..=2 {
        actor.send(publication(subject, 3, true));
        gates.entered(subject, 3);
    }
    // The old per-request thread owner cannot preserve either identity after
    // its cancelled Flight has completed and released the original inputs.
    assert_eq!(gates.thread(1, 3), original_threads[0]);
    assert_eq!(gates.thread(2, 3), original_threads[1]);
    gates.release(2, 3);
    gates.release(1, 3);
    for messages in [&first, &second] {
        assert_result(messages, 3, json!({"status":"committed","duplicate":false}));
    }
    actor.stop();
    assert_eq!(gates.active.load(Ordering::SeqCst), 0);
    assert_recovered(&fixture, [Some("3"), Some("3")]);
}

#[test]
fn publication_selector_panic_rejects_joins_and_fresh_owner_recovers_the_same_store() {
    let fixture = Fixture::new(2);
    let mut core = engine(Arc::new(|_, raw, _, _| {
        let input = parse_json(raw).unwrap();
        assert_ne!(
            input["publishVersion"], 1,
            "synthetic publication selector panic"
        );
        Ok(application_output())
    }));
    core.create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let (release, _) = mpsc::sync_channel(1);
    let mut actor = RunningActor::new(core, release);
    let (messages, _) = actor.connect(1, 1);
    assert_eq!(receive(&messages)["kind"], "snapshot");
    actor.send(publication(1, 1, true));
    assert_result(
        &messages,
        1,
        json!({"status":"rejected","code":"selection_evaluation_panicked"}),
    );
    assert_eq!(
        actor.owner.take().unwrap().join().unwrap(),
        Err("selection_evaluation_panicked")
    );
    assert!(actor.shutdown.load(Ordering::Acquire));
    assert_recovered(&fixture, [None, None]);

    let mut core = engine(Arc::new(|_, raw, _, _| {
        let input = parse_json(raw).unwrap();
        if input["publishVersion"] == 1 {
            Ok(json!({"publishVersion":1,"topic":"updated",
                "payload":{"value":input["request"]["value"]}})
            .to_string())
        } else {
            Ok(application_output())
        }
    }));
    core.open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let (release, _) = mpsc::sync_channel(1);
    let mut fresh = RunningActor::new(core, release);
    let (messages, _) = fresh.connect(1, 1);
    assert_eq!(receive(&messages)["kind"], "snapshot");
    fresh.send(publication(1, 1, true));
    assert_result(
        &messages,
        1,
        json!({"status":"committed","duplicate":false}),
    );
    fresh.stop();
    assert_recovered(&fixture, [Some("1"), None]);
}
