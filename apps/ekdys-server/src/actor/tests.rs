use super::*;
use crate::{queue::bounded, test_support::package as admitted_package};
use ekdys_package::Package;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{SyncSender, TryRecvError},
    },
    thread::{self, JoinHandle},
};

const APPLICATION_SOURCE: &str =
    include_str!("../../../../tests/fixtures/plugins/chat-ts/plugin.js");
const WAIT: Duration = Duration::from_secs(3);

fn synthetic_extension() -> Package {
    let mut manifest = parse_json(include_str!(
        "../../../../tests/fixtures/plugins/autoreply-ts/plugin.json"
    ))
    .unwrap();
    manifest["contributions"] = json!([
        {"type":"event.subscription","id":"on-changed","topic":"changed"}
    ]);
    admitted_package(&manifest.to_string(), "synthetic extension")
}

mod authorization;
mod control_lifetime;
mod execution_failure;
#[cfg(all(feature = "sqlcipher", unix))]
mod publication_scheduling;
mod request_lifecycle;

struct RunningActor {
    input: QueueSender<Command>,
    control: ControlSender,
    release_evaluation: SyncSender<()>,
    shutdown: Arc<AtomicBool>,
    actor_metrics: QueueMetrics,
    outbound_metrics: QueueMetrics,
    owner: Option<JoinHandle<Result<(), &'static str>>>,
}

#[test]
fn accepted_burst_waits_for_reply_capacity_without_closing_a_live_reader() {
    let (mut actor, _) = availability_actor(Duration::from_secs(60));
    let (messages, closed) = actor.connect(1, 71);
    assert_eq!(receive(&messages)["kind"], "snapshot");
    for id in 1..=20 {
        actor.send(Command::Input {
            subject: 1,
            connection: 71,
            text: Zeroizing::new(json!({"id":id}).to_string()),
            deadline: Instant::now() + crate::engine::REQUEST_TIMEOUT,
        });
    }
    // Deliberately pause the consumer while the actor reaches its unchanged
    // eight-frame bound. Management must remain responsive during backpressure.
    actor.metrics_when(|metrics| metrics["outbound_queue"]["peak_queue_depth"] == 8);
    assert!(!closed.load(Ordering::Acquire));
    for id in 1..=20 {
        let result = receive(&messages);
        assert_eq!(result["kind"], "result");
        assert_eq!(result["id"], id);
        assert_eq!(result["status"], "rejected");
        assert_eq!(receive(&messages)["kind"], "snapshot");
    }
    assert!(!closed.load(Ordering::Acquire));
    assert_eq!(actor.outbound_metrics.snapshot().full, 0);
    // A consumer that remains blocked cannot retain accepted work indefinitely.
    // Its original deadline closes the old generation; a new connection recovers.
    let deadline = Instant::now() + Duration::from_millis(30);
    for id in 21..=40 {
        actor.send(Command::Input {
            subject: 1,
            connection: 71,
            text: Zeroizing::new(json!({"id":id}).to_string()),
            deadline,
        });
    }
    actor.metrics_when(|_| closed.load(Ordering::Acquire));
    drop(messages);
    let (fresh, fresh_closed) = actor.connect(1, 72);
    assert_eq!(receive(&fresh)["kind"], "snapshot");
    assert!(!fresh_closed.load(Ordering::Acquire));
    actor.stop();
    drop(fresh);
    assert_eq!(actor.outbound_metrics.snapshot().depth, 0);
    assert_eq!(actor.outbound_metrics.snapshot().active_queues, 0);
}

impl RunningActor {
    fn new(application: impl Into<Application>, release_evaluation: SyncSender<()>) -> Self {
        let application = application.into();
        let actor_metrics = QueueMetrics::default();
        let outbound_metrics = QueueMetrics::default();
        let (input, commands) = bounded(32, actor_metrics.clone());
        let (control, controls) = control_channel(8, &commands);
        let shutdown = Arc::new(AtomicBool::new(false));
        let actor_gauge = actor_metrics.clone();
        let outbound_gauge = outbound_metrics.clone();
        let stop = shutdown.clone();
        let owner = thread::spawn(move || {
            run(
                application,
                commands,
                controls,
                stop,
                actor_gauge,
                outbound_gauge,
                NetworkMetrics::default(),
            )
        });
        Self {
            input,
            control,
            release_evaluation,
            shutdown,
            actor_metrics,
            outbound_metrics,
            owner: Some(owner),
        }
    }

    fn send(&self, command: Command) {
        assert!(
            self.input.try_send(command).is_ok(),
            "actor queue rejected work"
        );
    }

    fn connect(
        &self,
        subject: u8,
        connection: u64,
    ) -> (QueueReceiver<Zeroizing<String>>, Arc<AtomicBool>) {
        let (outbound, messages) = bounded(8, self.outbound_metrics.clone());
        let close = Arc::new(AtomicBool::new(false));
        self.send(Command::Connect {
            subject,
            connection,
            outbound,
            close: close.clone(),
            expires: Instant::now() + Duration::from_secs(60),
        });
        (messages, close)
    }

    fn control(&self, command: &str) -> String {
        self.control_action(ControlAction::Command(command.into()))
    }

    fn control_action(&self, action: ControlAction) -> String {
        let (request, received) = Control::new(action, Instant::now() + WAIT);
        assert!(self.control.try_send(request).is_ok());
        received.wait().expect("actor control reply")
    }

    fn metrics(&self) -> Value {
        parse_json(&self.control("metrics")).unwrap()
    }

    fn metrics_when(&self, ready: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            let metrics = self.metrics();
            if ready(&metrics) {
                return metrics;
            }
            assert!(Instant::now() < deadline, "actor did not settle");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn stop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        // Unblock the evaluator too if an assertion unwinds while it is held.
        let _ = self.release_evaluation.try_send(());
        if let Some(owner) = self.owner.take() {
            let result = owner.join();
            if !thread::panicking() {
                result
                    .expect("actor thread panicked")
                    .expect("actor cleanup failed");
            }
        }
    }
}

impl Drop for RunningActor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn receive(messages: &QueueReceiver<Zeroizing<String>>) -> Value {
    parse_json(&messages.recv_timeout(WAIT).expect("actor publication")).unwrap()
}

fn input(subject: u8, connection: u64, id: u64, revision: u64, value: &str) -> Command {
    Command::Input {
        deadline: Instant::now() + Duration::from_secs(1),
        subject,
        connection,
        text: json!({"version":1,"kind":"input","id":id,"revision":revision,
            "inputRevision":1,"action":"send","value":value})
        .to_string()
        .into(),
    }
}

fn assert_snapshot(message: &Value, revision: u64, floor: u64, items: &[&str]) {
    assert_eq!(message["version"], 1);
    assert_eq!(message["kind"], "snapshot");
    assert_eq!(message["revision"], revision);
    assert_eq!(message["inputRevision"], 1);
    assert_eq!(message["requestFloor"], floor);
    assert_eq!(message["view"]["inputBinding"], "declaration");
    assert_eq!(message["view"]["input"]["id"], "send");
    assert_eq!(
        message["view"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["text"].as_str().unwrap())
            .collect::<Vec<_>>(),
        items
    );
}

fn availability_actor(ttl: Duration) -> (RunningActor, Instant) {
    let mounted = Instant::now();
    let engine = crate::test_support::engine(
        admitted_package(
            include_str!("../../../../tests/fixtures/plugins/chat-ts/plugin.json"),
            APPLICATION_SOURCE,
        ),
        Some(admitted_package(
            include_str!("../../../../tests/fixtures/plugins/autoreply-ts/plugin.json"),
            "synthetic extension",
        )),
        ttl,
        Arc::new(|source, raw, _, _| {
            if source.source != APPLICATION_SOURCE {
                return Ok(json!({"eventVersion":1,"invocation":null}).to_string());
            }
            let input = parse_json(raw).unwrap();
            let count = if input["event"].is_null() {
                0
            } else {
                input["state"]["count"].as_u64().unwrap() + 1
            };
            Ok(json!({"eventVersion":1,"state":{"count":count},"view":{
                "inputBinding":"declaration","text":count.to_string(),
                "input":{"id":"send","label":"Send","maxBytes":512},"items":[]
            },"events":[]})
            .to_string())
        }),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let (release, _released) = mpsc::sync_channel(1);
    (RunningActor::new(engine, release), mounted)
}

fn assert_count_snapshot(message: &Value, revision: u64, token: u64, floor: u64, count: u64) {
    assert_eq!(
        message,
        &json!({"version":1,"kind":"snapshot","revision":revision,
        "inputRevision":token,"requestFloor":floor,"view":{
            "inputBinding":"declaration","text":count.to_string(),
            "input":{"id":"send","label":"Send","maxBytes":512},"items":[]
        }})
    );
}

#[test]
fn execution_query_preserves_two_subjects_publications_and_business_progress() {
    let engine = crate::test_support::engine(
        admitted_package(
            include_str!("../../../../tests/fixtures/plugins/chat-ts/plugin.json"),
            APPLICATION_SOURCE,
        ),
        None,
        Duration::from_secs(60),
        Arc::new(|_, raw, _, report| {
            // Only query ownership is under test; these are synthetic timings.
            report.elapsed_us = Some(50);
            let input = parse_json(raw).unwrap();
            let count = if input["event"].is_null() {
                0
            } else {
                input["state"]["count"].as_u64().unwrap() + 1
            };
            Ok(json!({"eventVersion":1,"state":{"count":count},"view":{
                "inputBinding":"declaration","text":count.to_string(),
                "input":{"id":"send","label":"Send","maxBytes":512},"items":[]
            },"events":[]})
            .to_string())
        }),
        ["subject:bob".into(), "subject:alice".into()],
    )
    .unwrap();
    let (release, _released) = mpsc::sync_channel(1);
    let mut actor = RunningActor::new(engine, release);
    let (first, _) = actor.connect(1, 1);
    let (second, _) = actor.connect(2, 1);
    assert_count_snapshot(&receive(&first), 1, 1, 0, 0);
    assert_count_snapshot(&receive(&second), 1, 1, 0, 0);
    actor.send(input(1, 1, 1, 1, "first subject operation"));
    assert_eq!(receive(&first)["status"], "accepted");
    assert_count_snapshot(&receive(&first), 2, 1, 1, 1);
    assert_count_snapshot(&receive(&second), 2, 1, 0, 1);
    actor.send(input(2, 1, 1, 2, "second subject operation"));
    assert_eq!(receive(&second)["status"], "accepted");
    assert_count_snapshot(&receive(&first), 3, 1, 1, 2);
    assert_count_snapshot(&receive(&second), 3, 1, 1, 2);

    let before = actor.metrics();
    let response = actor.control("executions");
    assert!(response.len() < 4096);
    let executions = parse_json(&response).unwrap();
    assert_eq!(executions["observed"], 3);
    assert_eq!(executions["samples"][0]["kind"], "initialization");
    for (position, subject) in [(1, "subject:bob"), (2, "subject:alice")] {
        assert_eq!(executions["samples"][position]["kind"], "client");
        assert_eq!(executions["samples"][position]["subject"], subject);
        assert_eq!(executions["samples"][position]["request_id"], 1);
    }
    assert_eq!(
        parse_json(&actor.control("executions")).unwrap(),
        executions
    );
    assert_eq!(actor.metrics(), before);
    assert_eq!(
        first.recv_timeout(Duration::from_millis(20)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    assert_eq!(
        second.recv_timeout(Duration::from_millis(20)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    assert_eq!(
        actor.control("executions extra"),
        "control_rejected unknown_control"
    );

    actor.send(input(1, 1, 2, 3, "fresh operation after observations"));
    assert_eq!(receive(&first)["status"], "accepted");
    assert_count_snapshot(&receive(&first), 4, 1, 2, 3);
    assert_count_snapshot(&receive(&second), 4, 1, 1, 3);
    let final_observations = parse_json(&actor.control("executions")).unwrap();
    assert_eq!(final_observations["observed"], 4);
    assert_eq!(final_observations["samples"], executions["samples"]);
    actor.stop();
}

fn assert_control_status(
    actor: &RunningActor,
    application_state: &str,
    application_error: Option<&str>,
    extension: Option<(&str, Option<&str>)>,
) {
    let before = actor.metrics();
    assert_eq!(
        parse_json(&actor.control("status")).unwrap(),
        json!({"authorization_locked":false, "execution":before["application_execution"], "rejected":before["rejected"],"application":{"id":"dev.ekdys.chat","state":application_state,
        "call_error":application_error},"extension":extension.map(|(state, error)| {
            json!({"id":"dev.ekdys.autoreply","state":state,"call_error":error})
        })})
    );
    assert_eq!(
        actor.metrics(),
        before,
        "status must not execute or publish"
    );
}

fn input_from_snapshot(subject: u8, id: u64, view: &Value, value: &str) -> Command {
    Command::Input {
        deadline: Instant::now() + Duration::from_secs(1),
        subject,
        connection: 1,
        text: json!({"version":1,"kind":"input","id":id,
            "revision":view["revision"],"inputRevision":view["inputRevision"],
            "action":"send","value":value})
        .to_string()
        .into(),
    }
}

#[test]
fn authorization_lock_notifies_both_clients_and_requires_fresh_approval_and_input() {
    let (mut actor, _) = availability_actor(Duration::from_secs(60));
    let (sender, sender_closed) = actor.connect(1, 1);
    let (peer, peer_closed) = actor.connect(2, 1);
    let original = receive(&sender);
    assert_eq!(receive(&peer), original);
    actor.send(input_from_snapshot(1, 1, &original, "before lock"));
    assert_eq!(receive(&sender)["status"], "accepted");
    let before_lock = receive(&sender);
    assert_eq!(receive(&peer)["revision"], before_lock["revision"]);
    let executions = actor.metrics()["application_execution"].clone();

    for _ in 0..2 {
        assert_eq!(actor.control("lock authorization"), "control_ok");
        for messages in [&sender, &peer] {
            assert_eq!(
                receive(messages),
                json!({"version":1,"kind":"unavailable",
                "code":"authorization_locked"})
            );
        }
        let status = parse_json(&actor.control("status")).unwrap();
        assert_eq!(status["authorization_locked"], true);
        for entry in ["application", "extension"] {
            assert_eq!(status[entry]["state"], "disabled");
            assert_eq!(status[entry]["call_error"], "authorization_locked");
        }
        assert_eq!(
            actor.control("start app"),
            "control_rejected authorization_locked"
        );
        assert_eq!(
            actor.control_action(ControlAction::ApproveApplication(Capability::AppHandle)),
            "control_rejected authorization_locked"
        );
    }
    assert_eq!(actor.metrics()["application_execution"], executions);
    assert_eq!(actor.control("unlock authorization"), "control_ok");
    for messages in [&sender, &peer] {
        assert_eq!(
            receive(messages),
            json!({"version":1,"kind":"unavailable",
            "code":"plugin_disabled"})
        );
    }
    assert_control_status(
        &actor,
        "disabled",
        Some("plugin_disabled"),
        Some(("disabled", Some("plugin_disabled"))),
    );
    assert_eq!(
        actor.control("start app"),
        "control_rejected permission_denied"
    );

    // A queued old UI action remains refused after unlock and spends its ID.
    actor.send(input_from_snapshot(1, 2, &before_lock, "old draft"));
    assert_eq!(receive(&sender)["code"], "plugin_disabled");
    assert_eq!(receive(&sender)["kind"], "unavailable");
    assert_eq!(
        actor.control_action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    for messages in [&sender, &peer] {
        assert_eq!(receive(messages)["code"], "plugin_disabled");
    }
    assert_eq!(actor.control("start app"), "control_ok");
    let restarted = receive(&sender);
    assert_count_snapshot(&restarted, 3, 3, 2, 0);
    assert_count_snapshot(&receive(&peer), 3, 3, 0, 0);
    assert_control_status(
        &actor,
        "enabled",
        None,
        Some(("disabled", Some("plugin_disabled"))),
    );

    actor.send(input_from_snapshot(1, 3, &before_lock, "stale input"));
    assert_eq!(receive(&sender)["code"], "stale_revision");
    let current = receive(&sender);
    assert_count_snapshot(&current, 3, 3, 3, 0);
    actor.send(input_from_snapshot(1, 4, &current, "new explicit action"));
    assert_eq!(receive(&sender)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 4, 3, 4, 1);
    let current = receive(&peer);
    assert_count_snapshot(&current, 4, 3, 0, 1);
    actor.send(input_from_snapshot(
        2,
        1,
        &current,
        "other subject continues",
    ));
    assert_eq!(receive(&peer)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 5, 3, 4, 2);
    assert_count_snapshot(&receive(&peer), 5, 3, 1, 2);
    assert!(!sender_closed.load(Ordering::Acquire));
    assert!(!peer_closed.load(Ordering::Acquire));
    assert_eq!(
        actor.control("lock authorization extra"),
        "control_rejected unknown_control"
    );
    actor.stop();
    assert!(sender_closed.load(Ordering::Acquire));
    assert!(peer_closed.load(Ordering::Acquire));
}

fn assert_no_publication_before(messages: &QueueReceiver<Zeroizing<String>>, deadline: Instant) {
    assert_eq!(
        messages.recv_timeout(deadline.saturating_duration_since(Instant::now())),
        Err(mpsc::RecvTimeoutError::Timeout),
        "actor published without a new application availability transition"
    );
}

#[test]
fn application_availability_is_published_once_per_management_transition() {
    let (mut actor, _) = availability_actor(Duration::from_secs(60));
    let (sender, sender_closed) = actor.connect(1, 1);
    let (peer, peer_closed) = actor.connect(2, 1);
    assert_count_snapshot(&receive(&sender), 1, 1, 0, 0);
    assert_count_snapshot(&receive(&peer), 1, 1, 0, 0);
    actor.send(input(1, 1, 1, 1, "first client"));
    assert_eq!(receive(&sender)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 2, 1, 1, 1);
    assert_count_snapshot(&receive(&peer), 2, 1, 0, 1);
    actor.send(input(2, 1, 1, 2, "second client"));
    assert_eq!(receive(&peer)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 3, 1, 1, 2);
    assert_count_snapshot(&receive(&peer), 3, 1, 1, 2);
    assert_control_status(&actor, "enabled", None, Some(("enabled", None)));

    assert_eq!(actor.control("stop app"), "control_ok");
    let unavailable = json!({"version":1,"kind":"unavailable","code":"plugin_disabled"});
    assert_eq!(receive(&sender), unavailable);
    assert_eq!(receive(&peer), unavailable);
    assert_control_status(
        &actor,
        "disabled",
        Some("plugin_disabled"),
        Some(("enabled", Some("dependency_unavailable"))),
    );
    let stopped = Instant::now();
    assert_eq!(actor.control("unknown"), "control_rejected unknown_control");
    assert_eq!(actor.control("stop extension"), "control_ok");
    assert_eq!(
        actor.control("start extension"),
        "control_rejected plugin_disabled"
    );
    assert_eq!(actor.metrics()["accepted"], 2);
    assert_control_status(
        &actor,
        "disabled",
        Some("plugin_disabled"),
        Some(("disabled", Some("plugin_disabled"))),
    );
    assert_no_publication_before(&sender, stopped + Duration::from_millis(1_150));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(actor.control("start app"), "control_ok");
    let restored = receive(&sender);
    assert_count_snapshot(&restored, 4, 4, 1, 0);
    assert_count_snapshot(&receive(&peer), 4, 4, 1, 0);
    assert_eq!(
        actor.control("start app"),
        "control_rejected application_already_running"
    );
    assert_eq!(actor.control("start extension"), "control_ok");
    assert_eq!(actor.control("stop extension"), "control_ok");
    assert_control_status(
        &actor,
        "enabled",
        None,
        Some(("disabled", Some("plugin_disabled"))),
    );
    assert_eq!(actor.metrics()["application_execution"]["count"], 4);
    assert_eq!(sender.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));
    actor.send(input_from_snapshot(
        1,
        2,
        &restored,
        "fresh input after restart",
    ));
    assert_eq!(receive(&sender)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 5, 4, 2, 1);
    assert_count_snapshot(&receive(&peer), 5, 4, 1, 1);
    assert_eq!(actor.metrics()["accepted"], 3);
    actor.stop();
    assert!(sender_closed.load(Ordering::Acquire));
    assert!(peer_closed.load(Ordering::Acquire));
    assert_eq!(sender.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(actor.actor_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.actor_metrics.snapshot().depth, 0);
    drop(sender);
    drop(peer);
    assert_eq!(actor.outbound_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.outbound_metrics.snapshot().depth, 0);
}

#[test]
fn application_availability_recovers_state_and_request_floors_after_explicit_reapproval() {
    let (mut actor, mounted) = availability_actor(Duration::from_secs(2));
    let (sender, sender_closed) = actor.connect(1, 1);
    let (peer, peer_closed) = actor.connect(2, 1);
    assert_count_snapshot(&receive(&sender), 1, 1, 0, 0);
    assert_count_snapshot(&receive(&peer), 1, 1, 0, 0);
    actor.send(input(1, 1, 1, 1, "first client"));
    assert_eq!(receive(&sender)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 2, 1, 1, 1);
    assert_count_snapshot(&receive(&peer), 2, 1, 0, 1);
    actor.send(input(2, 1, 1, 2, "second client"));
    assert_eq!(receive(&peer)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 3, 1, 1, 2);
    assert_count_snapshot(&receive(&peer), 3, 1, 1, 2);
    assert_eq!(actor.control("stop app"), "control_ok");
    let unavailable = json!({"version":1,"kind":"unavailable","code":"plugin_disabled"});
    assert_eq!(receive(&sender), unavailable);
    assert_eq!(receive(&peer), unavailable);

    // Restart immediately. The separate management-transition journey checks
    // periodic deduplication while stopped without consuming this short grant.
    assert_eq!(
        actor.control("start app"),
        "control_ok",
        "restart must succeed before the original grant expires"
    );
    let restored = receive(&sender);
    assert_count_snapshot(&restored, 4, 4, 1, 0);
    assert_count_snapshot(&receive(&peer), 4, 4, 1, 0);
    actor.send(input_from_snapshot(
        1,
        2,
        &restored,
        "new input before natural expiry",
    ));
    assert_eq!(
        receive(&sender)["status"],
        "accepted",
        "new input must commit after restart"
    );
    let committed = receive(&sender);
    assert_count_snapshot(&committed, 5, 4, 2, 1);
    assert_count_snapshot(&receive(&peer), 5, 4, 1, 1);
    let expired = json!({"version":1,"kind":"unavailable","code":"permission_denied"});
    let deadline = mounted + Duration::from_millis(3_300);
    for messages in [&sender, &peer] {
        let notification = messages
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("restart and new input succeeded, but natural grant expiry was not published");
        assert_eq!(parse_json(&notification).unwrap(), expired);
    }
    let expired_at = Instant::now();
    assert_control_status(
        &actor,
        "enabled",
        Some("permission_denied"),
        Some(("enabled", Some("permission_denied"))),
    );
    assert_no_publication_before(&sender, expired_at + Duration::from_millis(1_150));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));
    let before_rejection = actor.metrics();
    assert_eq!(before_rejection["accepted"], 3);
    assert_eq!(before_rejection["application_execution"]["count"], 5);
    actor.send(input_from_snapshot(
        1,
        3,
        &committed,
        "must not execute after expiry",
    ));
    assert_eq!(
        receive(&sender),
        json!({"version":1,"kind":"result","id":3,
        "status":"rejected","code":"permission_denied","revision":5})
    );
    assert_eq!(receive(&sender), expired);
    // Engine spends a valid new request ID before checking app authorization.
    actor.send(input_from_snapshot(
        1,
        3,
        &committed,
        "spent request cannot execute again",
    ));
    assert_eq!(
        receive(&sender),
        json!({"version":1,"kind":"result","id":3,
        "status":"rejected","code":"request_repeated","revision":5})
    );
    assert_eq!(receive(&sender), expired);
    let rejected = actor.metrics();
    assert_eq!(rejected["accepted"], 3);
    assert_eq!(rejected["rejected"], 2);
    assert_eq!(rejected["application_execution"]["count"], 5);
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(
        actor.control("approve app"),
        "control_rejected unknown_control",
        "an unconfirmed command cannot become an approval"
    );
    assert_eq!(
        actor.control("start app"),
        "control_rejected application_already_running"
    );
    assert_eq!(actor.metrics(), rejected);
    assert_eq!(sender.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));

    assert_eq!(
        actor.control_action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    let restored = receive(&sender);
    assert_count_snapshot(&restored, 5, 4, 3, 1);
    assert_count_snapshot(&receive(&peer), 5, 4, 1, 1);
    let approved = actor.metrics();
    assert_eq!(approved["accepted"], 3);
    assert_eq!(approved["rejected"], 2);
    assert_eq!(approved["application_execution"]["count"], 5);
    assert_control_status(
        &actor,
        "enabled",
        None,
        Some(("enabled", Some("permission_denied"))),
    );
    assert_eq!(
        approved["pipeline"]["fanout"]["count"].as_u64().unwrap(),
        rejected["pipeline"]["fanout"]["count"].as_u64().unwrap() + 1
    );
    actor.send(input_from_snapshot(
        1,
        3,
        &restored,
        "approval cannot revive a spent request",
    ));
    assert_eq!(
        receive(&sender),
        json!({"version":1,"kind":"result","id":3,
        "status":"rejected","code":"request_repeated","revision":5})
    );
    assert_count_snapshot(&receive(&sender), 5, 4, 3, 1);
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));
    actor.send(input_from_snapshot(
        1,
        4,
        &restored,
        "new input continues the retained state",
    ));
    assert_eq!(receive(&sender)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 6, 4, 4, 2);
    assert_count_snapshot(&receive(&peer), 6, 4, 1, 2);
    assert_eq!(actor.metrics()["application_execution"]["count"], 6);

    assert_eq!(actor.control("stop app"), "control_ok");
    assert_eq!(receive(&sender), unavailable);
    assert_eq!(receive(&peer), unavailable);
    assert_eq!(
        actor.control_action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    assert_eq!(receive(&sender), unavailable);
    assert_eq!(receive(&peer), unavailable);
    assert_eq!(actor.metrics()["application_execution"]["count"], 6);
    assert_eq!(actor.control("start app"), "control_ok");
    let restarted = receive(&sender);
    assert_count_snapshot(&restarted, 7, 7, 4, 0);
    assert_count_snapshot(&receive(&peer), 7, 7, 1, 0);
    actor.send(input_from_snapshot(
        1,
        5,
        &restarted,
        "fresh input after separately starting the approved app",
    ));
    assert_eq!(receive(&sender)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 8, 7, 5, 1);
    assert_count_snapshot(&receive(&peer), 8, 7, 1, 1);
    let completed = actor.metrics();
    assert_eq!(completed["accepted"], 5);
    assert_eq!(completed["rejected"], 3);
    assert_eq!(completed["application_execution"]["count"], 8);
    actor.stop();
    assert!(sender_closed.load(Ordering::Acquire));
    assert!(peer_closed.load(Ordering::Acquire));
    assert_eq!(sender.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(actor.actor_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.actor_metrics.snapshot().depth, 0);
    drop(sender);
    drop(peer);
    assert_eq!(actor.outbound_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.outbound_metrics.snapshot().depth, 0);
}

#[test]
fn configured_subjects_survive_owner_replacement_application_failure_and_inflight_close() {
    struct EvaluationOwner(Arc<AtomicBool>);
    impl Drop for EvaluationOwner {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let evaluator_dropped = Arc::new(AtomicBool::new(false));
    let evaluation_owner = EvaluationOwner(evaluator_dropped.clone());
    let evaluations = calls.clone();
    let (entered, evaluation_entered) = mpsc::sync_channel(1);
    let (release_evaluation, released) = mpsc::sync_channel(1);
    let released = Mutex::new(released);
    let engine = crate::test_support::engine(
        admitted_package(include_str!(
                "../../../../tests/fixtures/plugins/chat-ts/plugin.json"
            ), APPLICATION_SOURCE),
        None,
        Duration::from_secs(60),
        Arc::new(move |source, raw, _, _| {
            let _owner = &evaluation_owner;
            assert_eq!(source.source, APPLICATION_SOURCE);
            evaluations.fetch_add(1, Ordering::Relaxed);
            let input = parse_json(raw).unwrap();
            assert_ne!(input["event"]["value"], "synthetic panic", "synthetic actor failure");
            let held = match input["event"]["value"].as_str() {
                Some("synthetic failure") => Some("failure"),
                Some("synthetic obsolete") => Some("obsolete"),
                _ => None,
            };
            if let Some(held) = held {
                entered.send(held).unwrap();
                released
                    .lock()
                    .unwrap()
                    .recv_timeout(WAIT)
                    .map_err(|_| "fixture_release_timeout")?;
                if held == "failure" {
                    return Err("script_execution".into());
                }
            }
            // Replace only calculation. Engine still owns authorization, input
            // validation, event identity and atomic publication of this output.
            let mut messages = input["state"]["messages"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if !input["event"].is_null() {
                let event = &input["event"];
                messages.push(json!({"id":format!("m{}", event["id"]),
                    "text":format!("{}: {}", event["source"].as_str().unwrap(), event["value"].as_str().unwrap())}));
            }
            Ok(json!({"eventVersion":1,"state":{"messages":messages},"view":{
                "inputBinding":"declaration","text":"Synthetic actor journey",
                "input":{"id":"send","label":"Send","maxBytes":512},"items":messages
            },"events":[]}).to_string())
        }),
        ["subject:bob".into(), "subject:alice".into()],
    )
    .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1, "mount executes once");
    assert_eq!(
        serde_json::to_value(snapshot(&engine, 0, engine.view())).unwrap(),
        json!({"version":1,"kind":"unavailable","code":"invalid_subject"})
    );
    let mut actor = RunningActor::new(engine, release_evaluation);
    let (old, old_close) = actor.connect(1, 1);
    let (peer, peer_close) = actor.connect(2, 1);
    assert_snapshot(&receive(&old), 1, 0, &[]);
    assert_snapshot(&receive(&peer), 1, 0, &[]);
    assert_eq!(actor.control("unknown"), "control_rejected unknown_control");
    let before_approval = actor.metrics();
    assert_control_status(&actor, "enabled", None, None);
    for capability in [
        Capability::EventSubscribe,
        Capability::EventRead,
        Capability::AppInvoke,
    ] {
        assert_eq!(
            actor.control_action(ControlAction::ApproveExtension(capability)),
            "control_rejected extension_unavailable"
        );
    }
    assert_eq!(actor.metrics(), before_approval);
    assert_eq!(old.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));

    actor.send(input(1, 1, 1, 1, "synthetic first"));
    assert_eq!(
        receive(&old),
        json!({"version":1,"kind":"result","id":1,"status":"accepted",
            "code":"memory_accepted","revision":2})
    );
    assert_snapshot(&receive(&old), 2, 1, &["subject:bob: synthetic first"]);
    assert_snapshot(&receive(&peer), 2, 0, &["subject:bob: synthetic first"]);

    let (current, current_close) = actor.connect(1, 2);
    assert_snapshot(&receive(&current), 2, 1, &["subject:bob: synthetic first"]);
    assert!(old_close.load(Ordering::Acquire));
    assert_eq!(old.try_recv(), Err(TryRecvError::Disconnected));
    drop(old);
    actor.send(input(1, 1, 99, 2, "late old input"));
    actor.send(Command::Disconnected {
        subject: 1,
        connection: 1,
    });
    actor.send(input(1, 2, 2, 2, "synthetic failure"));
    assert_eq!(evaluation_entered.recv_timeout(WAIT).unwrap(), "failure");
    // Queue a fresh operation while calculation is definitely in flight. It
    // must wait for the failed call, then use the last committed application state.
    actor.send(input(1, 2, 3, 2, "synthetic recovered"));
    let queued = actor.actor_metrics.snapshot();
    assert_eq!(queued.depth, 1);
    assert_eq!(queued.wait.count, queued.dequeued);
    actor.release_evaluation.try_send(()).unwrap();

    assert_eq!(
        receive(&current),
        json!({"version":1,"kind":"result","id":2,"status":"rejected",
            "code":"script_execution","revision":2})
    );
    assert_snapshot(&receive(&current), 2, 2, &["subject:bob: synthetic first"]);
    assert_eq!(
        receive(&current),
        json!({"version":1,"kind":"result","id":3,"status":"accepted",
            "code":"memory_accepted","revision":3})
    );
    let expected = [
        "subject:bob: synthetic first",
        "subject:bob: synthetic recovered",
    ];
    assert_snapshot(&receive(&current), 3, 3, &expected);
    assert_snapshot(&receive(&peer), 3, 0, &expected);
    assert!(!current_close.load(Ordering::Acquire));
    assert!(!peer_close.load(Ordering::Acquire));

    // Each metrics reply is an actor-side barrier after publication. Compare
    // quiescent snapshots rather than claiming a transaction across metric locks.
    let metrics = actor.metrics();
    assert_eq!(metrics["accepted"], 2);
    assert_eq!(metrics["rejected"], 1);
    assert_eq!(metrics["pipeline"]["input_dequeued"], 4);
    assert_eq!(metrics["pipeline"]["input_stale"], 1);
    assert_eq!(metrics["pipeline"]["session_closed"], 0);
    assert_eq!(metrics["pipeline"]["dispatch"]["count"], 3);
    assert_eq!(metrics["application_execution"]["count"], 4);
    assert_eq!(metrics["pipeline"]["fanout"]["count"], 2);
    assert_eq!(calls.load(Ordering::Relaxed), 4);
    assert_eq!(metrics["actor_queue"]["depth"], 0);
    assert_eq!(metrics["actor_queue"]["dequeued"], 8);
    assert_eq!(metrics["actor_queue"]["wait"]["count"], 8);
    assert_eq!(metrics["outbound_queue"]["depth"], 0);
    assert_eq!(metrics["outbound_queue"]["dequeued"], 11);
    assert_eq!(metrics["outbound_queue"]["wait"]["count"], 11);
    assert_eq!(
        actor.metrics(),
        metrics,
        "metrics must not execute or publish"
    );
    assert_eq!(current.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));

    actor.send(input(1, 2, 4, 3, "synthetic obsolete"));
    assert_eq!(evaluation_entered.recv_timeout(WAIT).unwrap(), "obsolete");
    // The actual connection closes after evaluation starts. Queue its successor
    // before releasing a valid candidate so Engine's final connection guard must
    // reject the old work, then let the new owner observe only committed state.
    current_close.store(true, Ordering::Release);
    let (fresh, fresh_close) = actor.connect(1, 3);
    actor.release_evaluation.try_send(()).unwrap();
    assert_eq!(
        receive(&current),
        json!({"version":1,"kind":"result","id":4,"status":"rejected",
            "code":"session_closed","revision":3})
    );
    assert_snapshot(&receive(&current), 3, 4, &expected);
    assert_snapshot(&receive(&fresh), 3, 4, &expected);
    assert_eq!(current.try_recv(), Err(TryRecvError::Disconnected));
    drop(current);
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));

    actor.send(input(1, 3, 5, 3, "synthetic after close"));
    assert_eq!(
        receive(&fresh),
        json!({"version":1,"kind":"result","id":5,"status":"accepted",
            "code":"memory_accepted","revision":4})
    );
    let expected = [
        "subject:bob: synthetic first",
        "subject:bob: synthetic recovered",
        "subject:bob: synthetic after close",
    ];
    assert_snapshot(&receive(&fresh), 4, 5, &expected);
    assert_snapshot(&receive(&peer), 4, 0, &expected);
    assert!(!fresh_close.load(Ordering::Acquire));
    assert!(!peer_close.load(Ordering::Acquire));

    let metrics = actor.metrics();
    assert_eq!(metrics["accepted"], 3);
    assert_eq!(metrics["rejected"], 2);
    assert_eq!(metrics["pipeline"]["input_dequeued"], 6);
    assert_eq!(metrics["pipeline"]["input_stale"], 1);
    assert_eq!(metrics["pipeline"]["session_closed"], 1);
    assert_eq!(metrics["pipeline"]["dispatch"]["count"], 5);
    assert_eq!(metrics["application_execution"]["count"], 6);
    assert_eq!(metrics["pipeline"]["fanout"]["count"], 3);
    assert_eq!(calls.load(Ordering::Relaxed), 6);
    assert_eq!(metrics["actor_queue"]["depth"], 0);
    assert_eq!(metrics["actor_queue"]["dequeued"], 11);
    assert_eq!(metrics["actor_queue"]["wait"]["count"], 11);
    assert_eq!(metrics["outbound_queue"]["depth"], 0);
    assert_eq!(metrics["outbound_queue"]["dequeued"], 17);
    assert_eq!(metrics["outbound_queue"]["wait"]["count"], 17);
    assert_eq!(
        actor.metrics(),
        metrics,
        "metrics must not execute or publish after a connection closes"
    );
    assert_eq!(fresh.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));

    // An unexpected actor failure must revoke its clients and stop the other
    // owners too; it must not leave a listener accepting work for a dead actor.
    actor.send(input(1, 3, 6, 4, "synthetic panic"));
    assert!(actor.owner.take().unwrap().join().is_err());
    assert!(actor.shutdown.load(Ordering::Acquire));
    assert!(evaluator_dropped.load(Ordering::Acquire));
    assert!(current_close.load(Ordering::Acquire));
    assert!(fresh_close.load(Ordering::Acquire));
    assert!(peer_close.load(Ordering::Acquire));
    assert_eq!(fresh.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(actor.actor_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.actor_metrics.snapshot().depth, 0);
    drop(fresh);
    drop(peer);
    assert_eq!(actor.outbound_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.outbound_metrics.snapshot().depth, 0);
}

#[test]
fn rejected_request_ids_follow_the_same_safe_number_semantics_as_the_engine() {
    for raw in [r#"{"id":1}"#, r#"{"id":1.0}"#, r#"{"id":1e0}"#] {
        assert_eq!(request_id(raw), 1);
    }
    for raw in [
        r#"{"id":0}"#,
        r#"{"id":1.5}"#,
        r#"{"id":9007199254740992}"#,
        r#"{"id":1,"id":2}"#,
    ] {
        assert_eq!(request_id(raw), 0);
    }
}

#[test]
fn extension_failure_and_reapproval_only_publish_new_committed_business() {
    use ekdys_executor::{DeadlineReport, DeadlineStage, ExecutorError};

    let report = DeadlineReport {
        stage: DeadlineStage::Exchange,
        elapsed_ms: 1_000,
        spawn_started_ms: Some(2),
        spawn_finished_ms: Some(4),
        request_frame_bytes: 1_536,
        request_written: 1_536,
        response_received: 4,
        response_frame_bytes: Some(128),
        response_eof: false,
        worker_exited: false,
    };
    let diagnosis = json!({"code":"worker_deadline_exceeded","deadline_report":report});
    let extension_calls = AtomicUsize::new(0);
    let engine = crate::test_support::engine(
        admitted_package(include_str!(
                "../../../../tests/fixtures/plugins/chat-ts/plugin.json"
            ), APPLICATION_SOURCE),
        Some(synthetic_extension()),
        Duration::from_secs(60),
        Arc::new(move |source, raw, _, _| {
            // Only calculation is replaced; real actor/engine validation,
            // authorization, publication and trusted metrics remain in use.
            if source.source == APPLICATION_SOURCE {
                let input = parse_json(raw).unwrap();
                let count = if input["event"].is_null() {
                    0
                } else {
                    input["state"]["count"].as_u64().unwrap() + 1
                };
                let events = if input["event"].is_null() {
                    vec![]
                } else {
                    vec![json!({"topic":"changed","payload":null})]
                };
                return Ok(json!({"eventVersion":1,"state":{"count":count},"view":{
                    "inputBinding":"declaration","text":count.to_string(),
                    "input":{"id":"send","label":"Send","maxBytes":512},"items":[]
                },"events":events}).to_string());
            }
            match extension_calls.fetch_add(1, Ordering::SeqCst) {
                0 => Err(ExecutorError::DeadlineExceeded(report).into()),
                1 => Ok(json!({"eventVersion":1,"invocation":null}).to_string()),
                _ => Ok(json!({"eventVersion":1,"invocation":{"action":"send","value":"recovered reply"}}).to_string()),
            }
        }),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let (release, _released) = mpsc::sync_channel(1);
    let mut actor = RunningActor::new(engine, release);
    let (sender, sender_closed) = actor.connect(1, 1);
    let (peer, peer_closed) = actor.connect(2, 1);
    assert_count_snapshot(&receive(&sender), 1, 1, 0, 0);
    assert_count_snapshot(&receive(&peer), 1, 1, 0, 0);
    let initial = actor.metrics();
    assert_eq!(initial.get("application_last_error"), Some(&Value::Null));
    assert_eq!(initial.get("extension_last_error"), Some(&Value::Null));

    for id in 1..=3 {
        actor.send(input(1, 1, id, id, "accepted application input"));
        assert_eq!(
            receive(&sender),
            json!({"version":1,"kind":"result","id":id,
            "status":"accepted","code":"memory_accepted","revision":id+1})
        );
        // These exact public frames retain the normal schema even when the
        // extension's private execution report is available to management.
        assert_count_snapshot(&receive(&sender), id + 1, 1, id, id);
        assert_count_snapshot(&receive(&peer), id + 1, 1, 0, id);
        if id == 3 {
            // Only a successful application invocation produces another view.
            assert_count_snapshot(&receive(&sender), 5, 1, 3, 4);
            assert_count_snapshot(&receive(&peer), 5, 1, 0, 4);
        }
        let metrics = actor.metrics_when(|metrics| {
            metrics["extension_inflight"] == 0
                && metrics["accepted"] == id
                && metrics["extension_failed"] == 1
        });
        assert_eq!(metrics["extension_last_error"], diagnosis);
        assert_eq!(metrics.get("application_last_error"), Some(&Value::Null));
        assert_eq!(metrics["extension_committed"], u64::from(id == 3));
        assert_eq!(metrics["rejected"], 0);
        assert_eq!(sender.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));
        assert!(!sender_closed.load(Ordering::Acquire));
        assert!(!peer_closed.load(Ordering::Acquire));
    }
    let retained = actor.metrics();
    assert_eq!(retained["extension_last_error"], diagnosis);
    assert_eq!(retained["extension_failed"], 1);
    assert_eq!(retained["extension_committed"], 1);
    assert_eq!(retained["application_execution"]["count"], 5);
    assert_eq!(actor.control("revoke read"), "control_ok");
    assert_eq!(actor.control("revoke invoke"), "control_ok");
    assert_control_status(
        &actor,
        "enabled",
        None,
        Some(("disabled", Some("plugin_disabled"))),
    );
    for command in [
        "approve extension read",
        "approve extension subscribe",
        "approve extension invoke",
    ] {
        assert_eq!(actor.control(command), "control_rejected unknown_control");
    }
    assert_eq!(
        actor.control("start extension"),
        "control_rejected permission_denied"
    );
    assert_eq!(actor.metrics(), retained);
    assert_eq!(sender.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));

    for capability in [Capability::EventRead, Capability::EventSubscribe] {
        assert_eq!(
            actor.control_action(ControlAction::ApproveExtension(capability)),
            "control_ok"
        );
        assert_eq!(
            actor.control("start extension"),
            "control_rejected permission_denied",
            "approval of another capability cannot replace the missing invoke grant"
        );
        assert_eq!(actor.metrics(), retained);
        assert_control_status(
            &actor,
            "enabled",
            None,
            Some(("disabled", Some("plugin_disabled"))),
        );
        assert_eq!(sender.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));
    }
    assert_eq!(
        actor.control_action(ControlAction::ApproveExtension(Capability::AppInvoke)),
        "control_ok"
    );
    assert_eq!(actor.metrics(), retained);
    assert_control_status(
        &actor,
        "enabled",
        None,
        Some(("disabled", Some("plugin_disabled"))),
    );
    assert_eq!(sender.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));

    // All grants are valid now, but revocation left the extension disabled.
    // Its skipped notification must not return when it is explicitly started.
    actor.send(input(
        1,
        1,
        4,
        5,
        "manual input before separate extension start",
    ));
    assert_eq!(receive(&sender)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 6, 1, 4, 5);
    assert_count_snapshot(&receive(&peer), 6, 1, 0, 5);
    let before_start = actor.metrics();
    assert_eq!(before_start["accepted"], 4);
    assert_eq!(before_start["application_execution"]["count"], 6);
    assert_eq!(before_start["extension_committed"], 1);
    assert_eq!(before_start["extension_inflight"], 0);
    assert_eq!(actor.control("start extension"), "control_ok");
    assert_eq!(actor.metrics(), before_start);
    assert_control_status(&actor, "enabled", None, Some(("enabled", None)));
    assert_eq!(sender.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));

    actor.send(input(
        1,
        1,
        5,
        6,
        "new event after explicit extension start",
    ));
    assert_eq!(receive(&sender)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 7, 1, 5, 6);
    assert_count_snapshot(&receive(&peer), 7, 1, 0, 6);
    assert_count_snapshot(&receive(&sender), 8, 1, 5, 7);
    assert_count_snapshot(&receive(&peer), 8, 1, 0, 7);
    let recovered = actor.metrics_when(|metrics| {
        metrics["extension_inflight"] == 0 && metrics["extension_committed"] == 2
    });
    assert_eq!(recovered["accepted"], 5);
    assert_eq!(recovered["rejected"], 0);
    assert_eq!(recovered["application_execution"]["count"], 8);
    assert_eq!(recovered["extension_failed"], 1);
    assert_eq!(recovered["extension_last_error"], diagnosis);
    assert_eq!(recovered.get("application_last_error"), Some(&Value::Null));
    assert_eq!(sender.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Empty));
    actor.stop();
    assert!(sender_closed.load(Ordering::Acquire));
    assert!(peer_closed.load(Ordering::Acquire));
    drop(sender);
    drop(peer);
    assert_eq!(actor.actor_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.outbound_metrics.snapshot().active_queues, 0);
}

#[test]
fn shutdown_preserves_unpolled_extension_failures_and_releases_all_owners_before_recovery() {
    struct EvaluationOwner(Arc<AtomicBool>);
    impl Drop for EvaluationOwner {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    struct StoppingOwner {
        shutdown: Arc<AtomicBool>,
        release: SyncSender<()>,
        owner: Option<JoinHandle<Result<(), &'static str>>>,
    }
    impl Drop for StoppingOwner {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::Release);
            let _ = self.release.try_send(());
            if let Some(owner) = self.owner.take() {
                let _ = owner.join();
            }
        }
    }
    fn application_output(raw: &str) -> String {
        let input = parse_json(raw).unwrap();
        let count = if input["event"].is_null() {
            0
        } else {
            input["state"]["count"].as_u64().unwrap() + 1
        };
        let events = if input["event"].is_null() {
            vec![]
        } else {
            vec![json!({"topic":"changed","payload":null})]
        };
        json!({"eventVersion":1,"state":{"count":count},"view":{
            "inputBinding":"declaration","text":count.to_string(),
            "input":{"id":"send","label":"Send","maxBytes":512},"items":[]
        },"events":events})
        .to_string()
    }
    fn application() -> Package {
        admitted_package(
            include_str!("../../../../tests/fixtures/plugins/chat-ts/plugin.json"),
            APPLICATION_SOURCE,
        )
    }

    let mut terminals = vec![];
    for failure in [
        "extension_panicked",
        "script_execution",
        "worker_cancelled",
        "late_success",
        "actor_panicked",
    ] {
        let dropped = Arc::new(AtomicBool::new(false));
        let resource = EvaluationOwner(dropped.clone());
        let calls = Arc::new(AtomicUsize::new(0));
        let extension_calls = calls.clone();
        let application_calls = Arc::new(AtomicUsize::new(0));
        let application_evaluations = application_calls.clone();
        let (entered, started) = mpsc::sync_channel(1);
        let (cancelled, cancellation_observed) = mpsc::sync_channel(1);
        let (release, released) = mpsc::sync_channel(1);
        let released = Mutex::new(released);
        let engine = crate::test_support::engine(
            application(),
            Some(synthetic_extension()),
            Duration::from_secs(60),
            Arc::new(move |source, raw, cancellation, _| {
                let _resource = &resource;
                if source.source == APPLICATION_SOURCE {
                    application_evaluations.fetch_add(1, Ordering::Relaxed);
                    if failure == "actor_panicked" {
                        assert_ne!(
                            parse_json(raw).unwrap()["event"]["value"],
                            "synthetic actor shutdown panic",
                            "synthetic actor shutdown panic"
                        );
                    }
                    return Ok(application_output(raw));
                }
                extension_calls.fetch_add(1, Ordering::Relaxed);
                entered.send(()).unwrap();
                let deadline = Instant::now() + WAIT;
                while !cancellation.is_cancelled() {
                    assert!(
                        Instant::now() < deadline,
                        "shutdown did not cancel extension"
                    );
                    thread::yield_now();
                }
                cancelled.send(()).unwrap();
                released.lock().unwrap().recv_timeout(WAIT).unwrap();
                match failure {
                    "extension_panicked" | "actor_panicked" => {
                        panic!("synthetic extension shutdown panic")
                    }
                    "script_execution" => Err("script_execution".into()),
                    "worker_cancelled" => Err("worker_cancelled".into()),
                    "late_success" => Ok(json!({"eventVersion":1,"invocation":{
                        "action":"send","value":"late reply must never be applied"
                    }})
                    .to_string()),
                    _ => unreachable!(),
                }
            }),
            crate::test_support::subject_ids(),
        )
        .unwrap();
        let actor_metrics = QueueMetrics::default();
        let outbound_metrics = QueueMetrics::default();
        let (commands_tx, commands) = bounded(32, actor_metrics.clone());
        let (control, controls) = control_channel(8, &commands);
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop = shutdown.clone();
        let actor_gauge = actor_metrics.clone();
        let outbound_gauge = outbound_metrics.clone();
        let mut stopping = StoppingOwner {
            shutdown,
            release,
            owner: Some(thread::spawn(move || {
                run(
                    engine.into(),
                    commands,
                    controls,
                    stop,
                    actor_gauge,
                    outbound_gauge,
                    NetworkMetrics::default(),
                )
            })),
        };
        let mut clients = vec![];
        for subject in 1..=2 {
            let (outbound, messages) = bounded(8, outbound_metrics.clone());
            let close = Arc::new(AtomicBool::new(false));
            assert!(
                commands_tx
                    .try_send(Command::Connect {
                        subject,
                        connection: 1,
                        outbound,
                        close: close.clone(),
                        expires: Instant::now() + Duration::from_secs(60),
                    })
                    .is_ok()
            );
            assert_snapshot(&receive(&messages), 1, 0, &[]);
            clients.push((messages, close));
        }
        for id in 1..=2 {
            assert!(
                commands_tx
                    .try_send(input(1, 1, id, id, "accepted before stopping"))
                    .is_ok()
            );
            assert_eq!(receive(&clients[0].0)["status"], "accepted");
            assert_snapshot(&receive(&clients[0].0), id + 1, id, &[]);
            assert_snapshot(&receive(&clients[1].0), id + 1, 0, &[]);
            if id == 1 {
                started.recv_timeout(WAIT).unwrap();
            }
        }
        let (request, metrics) = Control::new(
            ControlAction::Command("metrics".into()),
            Instant::now() + WAIT,
        );
        control.try_send(request).unwrap();
        let metrics = parse_json(&metrics.wait().unwrap()).unwrap();
        assert_eq!(metrics["accepted"], 2);
        assert_eq!(metrics["extension_inflight"], 1);
        assert_eq!(metrics["extension_queue_peak"], 1);
        assert_eq!(metrics["extension_failed"], 0);
        // The extension cannot finish before shutdown cancels it. Its failure
        // therefore belongs to owner teardown, never a regular polling turn.
        if failure == "actor_panicked" {
            assert!(
                commands_tx
                    .try_send(input(1, 1, 3, 3, "synthetic actor shutdown panic"))
                    .is_ok()
            );
        } else {
            stopping.shutdown.store(true, Ordering::Release);
        }
        cancellation_observed.recv_timeout(WAIT).unwrap();
        assert!(stopping.shutdown.load(Ordering::Acquire));
        assert_eq!(
            actor_metrics.snapshot().active_queues,
            0,
            "actor input must close before joining the held extension"
        );
        assert!(matches!(
            commands_tx.try_send(input(1, 1, 3, 3, "must not enter a stopping actor")),
            Err(mpsc::TrySendError::Disconnected(_))
        ));
        for (messages, closed) in &clients {
            assert!(closed.load(Ordering::Acquire));
            assert_eq!(messages.try_recv(), Err(TryRecvError::Disconnected));
        }
        assert!(
            !dropped.load(Ordering::Acquire),
            "held extension must still own its evaluator until join"
        );
        stopping.release.send(()).unwrap();
        let joined = stopping.owner.take().unwrap().join();
        let terminal = if failure == "actor_panicked" {
            assert!(
                joined.is_err(),
                "actor panic must remain the thread terminal"
            );
            let panic = joined.unwrap_err();
            let message = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .expect("actor panic message");
            assert!(message.contains("synthetic actor shutdown panic"));
            Err("actor_panicked")
        } else {
            joined.unwrap()
        };
        terminals.push((failure, terminal));
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "queued extension must not start during teardown"
        );
        assert_eq!(
            application_calls.load(Ordering::Relaxed),
            3 + usize::from(failure == "actor_panicked"),
            "late extension output must not invoke the application"
        );
        assert!(
            dropped.load(Ordering::Acquire),
            "evaluator ownership survived shutdown"
        );
        assert_eq!(actor_metrics.snapshot().active_queues, 0);
        assert_eq!(actor_metrics.snapshot().depth, 0);
        for (messages, closed) in &clients {
            assert!(closed.load(Ordering::Acquire));
            assert_eq!(messages.try_recv(), Err(TryRecvError::Disconnected));
        }
        drop(clients);
        assert_eq!(outbound_metrics.snapshot().active_queues, 0);
        assert_eq!(outbound_metrics.snapshot().depth, 0);

        let recovered = crate::test_support::engine(
            application(),
            None,
            Duration::from_secs(60),
            Arc::new(|_, raw, _, _| Ok(application_output(raw))),
            crate::test_support::subject_ids(),
        )
        .unwrap();
        let (release, _released) = mpsc::sync_channel(1);
        let mut recovered = RunningActor::new(recovered, release);
        let (sender, sender_closed) = recovered.connect(1, 1);
        let (peer, peer_closed) = recovered.connect(2, 1);
        assert_snapshot(&receive(&sender), 1, 0, &[]);
        assert_snapshot(&receive(&peer), 1, 0, &[]);
        recovered.send(input(1, 1, 1, 1, "fresh operation after shutdown failure"));
        assert_eq!(receive(&sender)["status"], "accepted");
        assert_snapshot(&receive(&sender), 2, 1, &[]);
        assert_snapshot(&receive(&peer), 2, 0, &[]);
        recovered.stop();
        assert!(sender_closed.load(Ordering::Acquire));
        assert!(peer_closed.load(Ordering::Acquire));
    }
    assert_eq!(
        terminals,
        vec![
            ("extension_panicked", Err("extension_panicked")),
            ("script_execution", Err("script_execution")),
            ("worker_cancelled", Ok(())),
            ("late_success", Ok(())),
            ("actor_panicked", Err("actor_panicked")),
        ]
    );
}

#[test]
fn shutdown_during_application_restart_rejects_queued_work_before_a_new_actor_recovers() {
    struct EvaluationOwner(Arc<AtomicBool>);
    impl Drop for EvaluationOwner {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    for queue_control in [true, false] {
        let application_calls = Arc::new(AtomicUsize::new(0));
        let application_observed = application_calls.clone();
        let extension_calls = Arc::new(AtomicUsize::new(0));
        let extension_observed = extension_calls.clone();
        let released = Arc::new(AtomicBool::new(false));
        let resource = EvaluationOwner(released.clone());
        let initializations = AtomicUsize::new(0);
        let (entered, restarting) = mpsc::sync_channel(1);
        let (release, resumed) = mpsc::sync_channel(1);
        let resumed = Mutex::new(resumed);
        let engine = crate::test_support::engine(
            admitted_package(
                include_str!("../../../../tests/fixtures/plugins/chat-ts/plugin.json"),
                APPLICATION_SOURCE,
            ),
            Some(synthetic_extension()),
            Duration::from_secs(60),
            Arc::new(move |source, raw, _, _| {
                let _resource = &resource;
                if source.source != APPLICATION_SOURCE {
                    extension_observed.fetch_add(1, Ordering::Relaxed);
                    return Ok(json!({"eventVersion":1,"invocation":null}).to_string());
                }
                application_observed.fetch_add(1, Ordering::Relaxed);
                let input = parse_json(raw).unwrap();
                let initializing = input["event"].is_null();
                if initializing && initializations.fetch_add(1, Ordering::Relaxed) == 1 {
                    entered.send(()).unwrap();
                    resumed.lock().unwrap().recv_timeout(WAIT).unwrap();
                }
                let count = if initializing {
                    0
                } else {
                    input["state"]["count"].as_u64().unwrap() + 1
                };
                let events = if initializing {
                    vec![]
                } else {
                    vec![json!({"topic":"changed","payload":null})]
                };
                Ok(json!({"eventVersion":1,"state":{"count":count},"view":{
                "inputBinding":"declaration","text":count.to_string(),
                "input":{"id":"send","label":"Send","maxBytes":512},"items":[]
            },"events":events})
                .to_string())
            }),
            crate::test_support::subject_ids(),
        )
        .unwrap();
        let mut actor = RunningActor::new(engine, release);
        let (sender, sender_closed) = actor.connect(1, 1);
        let (peer, peer_closed) = actor.connect(2, 1);
        assert_count_snapshot(&receive(&sender), 1, 1, 0, 0);
        assert_count_snapshot(&receive(&peer), 1, 1, 0, 0);
        for subject in 1..=2 {
            actor.send(input(subject, 1, 1, u64::from(subject), "normal input"));
            let (origin, other) = if subject == 1 {
                (&sender, &peer)
            } else {
                (&peer, &sender)
            };
            assert_eq!(receive(origin)["status"], "accepted");
            let revision = u64::from(subject) + 1;
            assert_count_snapshot(&receive(origin), revision, 1, 1, u64::from(subject));
            assert_count_snapshot(
                &receive(other),
                revision,
                1,
                u64::from(subject == 2),
                u64::from(subject),
            );
            actor.metrics_when(|metrics| {
                metrics["accepted"] == subject && metrics["extension_inflight"] == 0
            });
        }
        assert_eq!(application_calls.load(Ordering::Relaxed), 3);
        assert_eq!(extension_calls.load(Ordering::Relaxed), 2);
        assert_eq!(actor.control("stop app"), "control_ok");
        for messages in [&sender, &peer] {
            assert_eq!(receive(messages)["kind"], "unavailable");
        }
        let (request, restarted) = Control::new(
            ControlAction::Command("start app".into()),
            Instant::now() + WAIT,
        );
        actor.control.try_send(request).unwrap();
        restarting.recv_timeout(WAIT).unwrap();
        actor.shutdown.store(true, Ordering::Release);
        // Restart is already in progress. Its next committed revision and fresh
        // input token are both 4, so this queued input would otherwise be valid.
        actor.send(input_from_snapshot(
            1,
            2,
            &json!({"revision":4,"inputRevision":4}),
            "must not run after shutdown",
        ));
        let queued_control = queue_control.then(|| {
            let (request, received) = Control::new(
                ControlAction::Command("metrics".into()),
                Instant::now() + WAIT,
            );
            actor.control.try_send(request).unwrap();
            received
        });
        actor.release_evaluation.try_send(()).unwrap();
        assert_eq!(
            restarted.wait().unwrap(),
            "control_rejected server_stopping"
        );
        actor.stop();
        let publications = [&sender, &peer].map(|messages| {
            messages
                .try_iter()
                .map(|raw| parse_json(&raw).unwrap())
                .collect::<Vec<_>>()
        });
        let application_count = application_calls.load(Ordering::Relaxed);
        let extension_count = extension_calls.load(Ordering::Relaxed);
        let control_result = queued_control.map(|reply| reply.wait());
        assert!(sender_closed.load(Ordering::Acquire));
        assert!(peer_closed.load(Ordering::Acquire));
        assert!(released.load(Ordering::Acquire));
        assert_eq!(sender.try_recv(), Err(TryRecvError::Disconnected));
        assert_eq!(peer.try_recv(), Err(TryRecvError::Disconnected));
        let input_metrics = actor.actor_metrics.snapshot();
        assert_eq!(input_metrics.active_queues, 0);
        assert_eq!(input_metrics.depth, 0);
        assert_eq!(
            input_metrics.enqueued,
            input_metrics.dequeued + input_metrics.discarded
        );
        drop(sender);
        drop(peer);
        assert_eq!(actor.outbound_metrics.snapshot().active_queues, 0);
        assert_eq!(actor.outbound_metrics.snapshot().depth, 0);

        let (mut recovered, _) = availability_actor(Duration::from_secs(60));
        let (sender, sender_closed) = recovered.connect(1, 1);
        let (peer, peer_closed) = recovered.connect(2, 1);
        assert_count_snapshot(&receive(&sender), 1, 1, 0, 0);
        assert_count_snapshot(&receive(&peer), 1, 1, 0, 0);
        recovered.send(input(1, 1, 1, 1, "fresh operation after shutdown"));
        assert_eq!(receive(&sender)["status"], "accepted");
        assert_count_snapshot(&receive(&sender), 2, 1, 1, 1);
        assert_count_snapshot(&receive(&peer), 2, 1, 0, 1);
        recovered.stop();
        assert!(sender_closed.load(Ordering::Acquire));
        assert!(peer_closed.load(Ordering::Acquire));
        drop(sender);
        drop(peer);
        assert_eq!(recovered.actor_metrics.snapshot().active_queues, 0);
        assert_eq!(recovered.outbound_metrics.snapshot().active_queues, 0);

        // Check the regression only after both actor owners have joined and every
        // fixture has recovered or closed, including on the old-production run.
        assert_eq!(
            application_count, 4,
            "shutdown admitted a new application call"
        );
        assert_eq!(
            extension_count, 2,
            "shutdown started a new extension delivery"
        );
        assert_eq!(
            control_result,
            queue_control.then_some(Err("control_unavailable"))
        );
        for messages in &publications {
            assert!(
                messages.is_empty(),
                "shutdown published a late restart or queued input result"
            );
        }
    }
}

#[test]
fn abandoned_management_cannot_restart_application_and_fresh_request_recovers() {
    let (mut actor, _) = availability_actor(Duration::from_secs(60));
    assert_eq!(actor.control("stop app"), "control_ok");
    for stale in 0..3 {
        let deadline = Instant::now() + if stale == 1 { Duration::ZERO } else { WAIT };
        let (request, received) =
            Control::new(ControlAction::Command("start app".into()), deadline);
        if stale == 2 {
            received.cancel();
        }
        let waiting = if stale == 0 {
            drop(received);
            None
        } else {
            Some(received)
        };
        actor.control.try_send(request).unwrap();
        assert_control_status(
            &actor,
            "disabled",
            Some("plugin_disabled"),
            Some(("enabled", Some("dependency_unavailable"))),
        );
        if let Some(waiting) = waiting {
            assert!(waiting.wait().is_err());
        }
    }
    assert_eq!(actor.control("start app"), "control_ok");
    assert_control_status(
        &actor,
        "enabled",
        None,
        Some(("enabled", Some("dependency_unavailable"))),
    );
    assert_eq!(
        actor.control_action(ControlAction::RevokeApplication(Capability::AppHandle)),
        "control_ok"
    );
    for stale in 0..3 {
        let deadline = Instant::now() + if stale == 1 { Duration::ZERO } else { WAIT };
        let (request, received) = Control::new(
            ControlAction::ApproveApplication(Capability::AppHandle),
            deadline,
        );
        if stale == 2 {
            received.cancel();
        }
        let waiting = if stale == 0 {
            drop(received);
            None
        } else {
            Some(received)
        };
        actor.control.try_send(request).unwrap();
        assert_eq!(
            actor.control("start app"),
            "control_rejected permission_denied"
        );
        if let Some(waiting) = waiting {
            assert!(waiting.wait().is_err());
        }
    }
    assert_eq!(
        actor.control_action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    assert_eq!(actor.control("start app"), "control_ok");
    actor.stop();
}
