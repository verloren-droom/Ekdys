//! Gate only pure calculation; the real actor retains Host, Store and joins.

use super::*;
use crate::{Command, queue};
use std::sync::mpsc::{RecvTimeoutError, TryRecvError, TrySendError};

const WAIT: Duration = Duration::from_secs(3);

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

/// Two independent gates cannot serialize the two subjects in the fixture.
struct Gates {
    release: [SyncSender<()>; 2],
    entered: Receiver<(u8, u64)>,
    finished: Receiver<(u8, u64)>,
    cancelled: Receiver<(u8, u64)>,
    active: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
}

impl Gates {
    fn entered(&self, subject: u8, id: u64) {
        assert_eq!(self.entered.recv_timeout(WAIT), Ok((subject, id)));
    }

    fn release(&self, subject: u8, id: u64) {
        self.release[usize::from(subject - 1)].try_send(()).unwrap();
        assert_eq!(self.finished.recv_timeout(WAIT), Ok((subject, id)));
    }
}

impl Drop for Gates {
    fn drop(&mut self) {
        // Always release every potentially held subject before StorageActor's
        // Drop joins, including when a regression makes an assertion unwind.
        for release in &self.release {
            let _ = release.try_send(());
        }
    }
}

fn start(fixture: &Fixture) -> (StorageActor, Gates) {
    let mut engine = storage_engine(StartupAuthorization::Approved, false);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        engine.write_storage(RECORD, None, ORIGINAL, ekdys_storage::Compression::Disabled),
        Ok(1)
    );
    let (first_release, first_gate) = mpsc::sync_channel(1);
    let (second_release, second_gate) = mpsc::sync_channel(1);
    let gates = [Mutex::new(first_gate), Mutex::new(second_gate)];
    let (entered, entries) = mpsc::sync_channel(8);
    let (finished, completions) = mpsc::sync_channel(8);
    let (cancelled, cancellations) = mpsc::sync_channel(8);
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let (executing, maximum) = (active.clone(), peak.clone());
    engine.evaluate = Arc::new(move |_, raw, signal, _| {
        let input = parse_json(raw).unwrap();
        if input["dataVersion"] != 1 {
            return Ok(application_output(raw));
        }
        let subject = match input["request"]["source"].as_str().unwrap() {
            "subject:1" => 1_u8,
            "subject:2" => 2_u8,
            _ => panic!("data task lost its authenticated subject"),
        };
        let id = input["request"]["id"].as_u64().unwrap();
        let _completed = Completed {
            active: executing.clone(),
            finished: finished.clone(),
            request: (subject, id),
        };
        let count = executing.fetch_add(1, Ordering::SeqCst) + 1;
        maximum.fetch_max(count, Ordering::SeqCst);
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
                return Err("fixture_data_gate_timeout".into());
            }
            match gate.recv_timeout(remaining.min(Duration::from_millis(5))) {
                Ok(()) => break,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("fixture_data_gate_disconnected".into());
                }
            }
        }
        // Deliberately return valid output after cancellation. Final actor and
        // Engine checks, rather than a cooperative fixture, must protect Store.
        let command = parse_json(input["request"]["value"].as_str().unwrap()).unwrap();
        if let Some(total) = command["totalBytes"].as_u64() {
            return Ok(
                json!({"dataVersion":1,"operation":"write_upload","record":RECORD,
                "expected":command["expected"],"totalBytes":total})
                .to_string(),
            );
        }
        Ok(json!({"dataVersion":1,"operation":"write","record":RECORD,
            "expected":command["expected"],"value":command["value"]})
        .to_string())
    });
    (
        StorageActor::new(engine),
        Gates {
            release: [first_release, second_release],
            entered: entries,
            finished: completions,
            cancelled: cancellations,
            active,
            peak,
        },
    )
}

fn connect(
    actor: &StorageActor,
    subject: u8,
    connection: u64,
) -> (queue::Receiver<zeroize::Zeroizing<String>>, Arc<AtomicBool>) {
    let (outbound, messages) = queue::bounded(8, queue::QueueMetrics::default());
    let close = Arc::new(AtomicBool::new(false));
    assert!(
        actor
            ._input
            .try_send(Command::Connect {
                subject,
                connection,
                outbound,
                close: close.clone(),
                expires: Instant::now() + Duration::from_secs(60),
            })
            .is_ok()
    );
    assert_eq!(receive(&messages)["kind"], "snapshot");
    (messages, close)
}

fn receive(messages: &queue::Receiver<zeroize::Zeroizing<String>>) -> Value {
    parse_json(&messages.recv_timeout(WAIT).unwrap()).unwrap()
}

fn write(subject: u8, connection: u64, id: u64, expected: u64, value: &str) -> Command {
    Command::Input {
        subject,
        connection,
        deadline: Instant::now() + Duration::from_secs(1),
        text: json!({"version":1,"kind":"data","id":id,"revision":1,
            "inputRevision":1,"action":"append",
            "value":json!({"expected":expected.to_string(),"value":value}).to_string()})
        .to_string()
        .into(),
    }
}

fn send(actor: &StorageActor, command: Command) {
    assert!(actor._input.try_send(command).is_ok());
}

fn upload(subject: u8, connection: u64, text: Value) -> Command {
    Command::Input {
        subject,
        connection,
        deadline: Instant::now() + crate::engine::REQUEST_TIMEOUT,
        text: text.to_string().into(),
    }
}

fn assert_committed(
    messages: &queue::Receiver<zeroize::Zeroizing<String>>,
    id: u64,
    revision: u64,
) {
    assert_eq!(
        receive(messages),
        json!({"version":1,"kind":"data_result","id":id,"status":"committed",
            "operation":"write","revision":revision.to_string(),"value":null})
    );
}

fn assert_recovered(fixture: &Fixture, revision: u64, value: &[u8]) {
    let mut recovered = storage_engine(StartupAuthorization::Approved, false);
    recovered
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    record(&mut recovered, revision, value);
    recovered.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn upload_begin_and_final_selector_overlap_other_subject_but_keep_commit_order() {
    let fixture = Fixture::new();
    let (actor, gates) = start(&fixture);
    let (first, _) = connect(&actor, 1, 1);
    let (second, _) = connect(&actor, 2, 1);
    let content = b"bounded upload";
    send(
        &actor,
        upload(
            2,
            1,
            json!({"version":1,"kind":"upload","operation":"begin","id":1,"revision":1,
            "inputRevision":1,"action":"append","value":json!({
                "totalBytes":content.len(),"expected":"2"
            }).to_string()}),
        ),
    );
    gates.entered(2, 1);
    send(&actor, write(1, 1, 1, 1, "before the append"));
    gates.entered(1, 1);
    assert_eq!(gates.active.load(Ordering::SeqCst), 2);
    gates.release(1, 1);
    assert_eq!(first.try_recv(), Err(TryRecvError::Empty));
    gates.release(2, 1);
    assert_eq!(
        receive(&second),
        json!({"version":1,"kind":"upload_result","id":1,
        "uploadId":1,"status":"staged","code":"upload_staged","nextOffset":0,"totalBytes":content.len()})
    );
    assert_committed(&first, 1, 2);

    send(
        &actor,
        upload(
            2,
            1,
            json!({"version":1,"kind":"upload","operation":"append","id":2,"uploadId":1,
            "offset":0,"value":data_encoding::BASE64.encode(content)}),
        ),
    );
    // The selector receives only the original begin metadata and request ID.
    gates.entered(2, 1);
    send(&actor, write(1, 1, 2, 3, "after the upload"));
    gates.entered(1, 2);
    assert_eq!(gates.active.load(Ordering::SeqCst), 2);
    gates.release(1, 2);
    assert_eq!(first.try_recv(), Err(TryRecvError::Empty));
    gates.release(2, 1);
    assert_eq!(
        receive(&second),
        json!({"version":1,"kind":"upload_result","id":2,
        "uploadId":1,"status":"committed","code":"storage_committed","recordRevision":"3"})
    );
    assert_committed(&first, 2, 4);
    actor.finish();
    assert_recovered(&fixture, 4, b"after the upload");
}

#[test]
fn data_actor_overlaps_subjects_preserves_fifo_and_cancels_old_work_before_fresh_recovery() {
    let fixture = Fixture::new();
    let (actor, gates) = start(&fixture);
    let (first, _) = connect(&actor, 1, 1);
    let (second, _) = connect(&actor, 2, 1);
    send(&actor, write(1, 1, 1, 1, "first ordered write"));
    gates.entered(1, 1);
    send(&actor, write(2, 1, 1, 2, "second ordered write"));
    gates.entered(2, 1);
    assert_eq!(gates.active.load(Ordering::SeqCst), 2);
    gates.release(2, 1);
    // The second selector has returned, but must not finish Store ahead of the
    // held first one. Reversing finish order would make its expected=2 fail.
    for messages in [&first, &second] {
        assert_eq!(
            messages.recv_timeout(Duration::from_millis(20)),
            Err(RecvTimeoutError::Timeout)
        );
    }
    gates.release(1, 1);
    assert_committed(&first, 1, 2);
    assert_committed(&second, 1, 3);

    for subject in 1..=2 {
        send(
            &actor,
            write(subject, 1, 2, 3, "cancelled output must not commit"),
        );
        gates.entered(subject, 2);
    }
    send(&actor, write(1, 1, 3, 3, "first explicit recovery"));
    send(&actor, write(2, 1, 3, 4, "second explicit recovery"));
    let deadline = Instant::now() + WAIT;
    loop {
        let metrics = parse_json(&actor.command("metrics")).unwrap();
        if metrics["actor_queue"]["depth"] == 1 {
            assert_eq!(metrics["pipeline"]["selection_inflight_peak"], 2);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "actor did not retain one blocked command"
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(gates.entered.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(
        actor.action(ControlAction::RevokeApplication(Capability::StorageWrite)),
        "control_ok"
    );
    assert_eq!(
        actor.action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );
    let mut cancelled = [
        gates.cancelled.recv_timeout(WAIT).unwrap(),
        gates.cancelled.recv_timeout(WAIT).unwrap(),
    ];
    cancelled.sort_unstable();
    assert_eq!(cancelled, [(1, 2), (2, 2)]);
    gates.release(2, 2);
    gates.release(1, 2);
    for messages in [&first, &second] {
        assert_eq!(
            receive(messages),
            json!({"version":1,"kind":"data_result","id":2,
                "status":"rejected","code":"worker_cancelled"})
        );
    }
    let mut recovered = [
        gates.entered.recv_timeout(WAIT).unwrap(),
        gates.entered.recv_timeout(WAIT).unwrap(),
    ];
    recovered.sort_unstable();
    assert_eq!(recovered, [(1, 3), (2, 3)]);
    gates.release(2, 3);
    gates.release(1, 3);
    assert_committed(&first, 3, 4);
    assert_committed(&second, 3, 5);
    assert_eq!(gates.peak.load(Ordering::SeqCst), 2);
    actor.finish();
    assert_eq!(gates.active.load(Ordering::SeqCst), 0);
    assert_recovered(&fixture, 5, b"second explicit recovery");
}

#[test]
fn data_actor_replacement_and_shutdown_close_admission_before_joining_held_tasks() {
    let fixture = Fixture::new();
    let (mut actor, gates) = start(&fixture);
    let (old, old_close) = connect(&actor, 1, 1);
    let (peer, peer_close) = connect(&actor, 2, 1);
    send(&actor, write(1, 1, 1, 1, "old connection output"));
    gates.entered(1, 1);
    let (current, current_close) = connect(&actor, 1, 2);
    assert!(old_close.load(Ordering::Acquire));
    assert_eq!(gates.cancelled.recv_timeout(WAIT), Ok((1, 1)));
    send(&actor, write(1, 2, 2, 1, "new connection recovery"));
    gates.release(1, 1);
    gates.entered(1, 2);
    assert_eq!(old.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(current.try_recv(), Err(TryRecvError::Empty));
    gates.release(1, 2);
    assert_committed(&current, 2, 2);

    send(&actor, write(1, 2, 3, 2, "stopping first output"));
    gates.entered(1, 3);
    send(&actor, write(2, 1, 1, 2, "stopping second output"));
    gates.entered(2, 1);
    send(&actor, write(1, 2, 4, 2, "blocked work must not execute"));
    send(&actor, write(2, 1, 2, 2, "queued work must not execute"));
    actor.shutdown.store(true, Ordering::Release);
    let mut cancelled = [
        gates.cancelled.recv_timeout(WAIT).unwrap(),
        gates.cancelled.recv_timeout(WAIT).unwrap(),
    ];
    cancelled.sort_unstable();
    assert_eq!(cancelled, [(1, 3), (2, 1)]);
    let deadline = Instant::now() + WAIT;
    while actor.input_metrics.snapshot().active_queues != 0 {
        assert!(
            Instant::now() < deadline,
            "actor did not close admission before join"
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert!(current_close.load(Ordering::Acquire));
    assert!(peer_close.load(Ordering::Acquire));
    let drained = actor.input_metrics.snapshot();
    assert_eq!(drained.depth, 0);
    assert_eq!(drained.enqueued, drained.dequeued + drained.discarded);
    assert!(matches!(
        actor
            ._input
            .try_send(write(1, 2, 5, 2, "new work after stop")),
        Err(TrySendError::Disconnected(_))
    ));
    assert!(
        !actor.owner.as_ref().unwrap().is_finished(),
        "actor detached held data tasks"
    );
    assert_eq!(gates.active.load(Ordering::SeqCst), 2);
    gates.release(2, 1);
    gates.release(1, 3);
    assert_eq!(actor.owner.take().unwrap().join().unwrap(), Ok(()));
    assert_eq!(gates.active.load(Ordering::SeqCst), 0);
    assert!(matches!(
        gates.entered.try_recv(),
        Err(TryRecvError::Empty | TryRecvError::Disconnected)
    ));
    for messages in [&current, &peer] {
        assert_eq!(messages.try_recv(), Err(TryRecvError::Disconnected));
    }
    assert_recovered(&fixture, 2, b"new connection recovery");
}
