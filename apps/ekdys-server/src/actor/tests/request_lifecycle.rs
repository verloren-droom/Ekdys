use super::*;

fn count_output(input: &Value) -> String {
    let count = if input["event"].is_null() {
        0
    } else {
        input["state"]["count"].as_u64().unwrap() + 1
    };
    json!({"eventVersion":1,"state":{"count":count},"view":{
        "inputBinding":"declaration","text":count.to_string(),
        "input":{"id":"send","label":"Send","maxBytes":512},"items":[]
    },"events":[]})
    .to_string()
}

#[test]
fn queued_expiry_skips_evaluation_and_request_floor_then_fresh_work_recovers() {
    let calls = Arc::new(AtomicUsize::new(0));
    let evaluations = calls.clone();
    let (entered, evaluation_entered) = mpsc::sync_channel(1);
    let (release_evaluation, released) = mpsc::sync_channel(1);
    let released = Mutex::new(released);
    let engine = crate::test_support::engine(
        admitted_package(
            include_str!("../../../../../tests/fixtures/plugins/chat-ts/plugin.json"),
            APPLICATION_SOURCE,
        ),
        None,
        Duration::from_secs(60),
        Arc::new(move |source, raw, _, _| {
            assert_eq!(source.source, APPLICATION_SOURCE);
            evaluations.fetch_add(1, Ordering::Relaxed);
            let input = parse_json(raw).unwrap();
            if input["event"]["value"] == "held operation" {
                entered.send(()).unwrap();
                released
                    .lock()
                    .unwrap()
                    .recv_timeout(WAIT)
                    .map_err(|_| "fixture_release_timeout")?;
            }
            // Only calculation is replaced; the original actor and Engine
            // still own the queue, request lifetime and state publication.
            Ok(count_output(&input))
        }),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let mut actor = RunningActor::new(engine, release_evaluation);
    let (messages, close) = actor.connect(1, 1);
    assert_count_snapshot(&receive(&messages), 1, 1, 0, 0);

    actor.send(input(1, 1, 1, 1, "held operation"));
    evaluation_entered.recv_timeout(WAIT).unwrap();
    let deadline = Instant::now() + Duration::from_millis(40);
    let mut queued = input(1, 1, 2, 2, "expired operation");
    if let Command::Input {
        deadline: queued_deadline,
        ..
    } = &mut queued
    {
        *queued_deadline = deadline;
    }
    actor.send(queued);
    assert_eq!(actor.actor_metrics.snapshot().depth, 1);
    while Instant::now() < deadline {
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
    }
    actor.release_evaluation.try_send(()).unwrap();

    assert_eq!(
        receive(&messages),
        json!({"version":1,"kind":"result","id":1,"status":"accepted",
            "code":"memory_accepted","revision":2})
    );
    assert_count_snapshot(&receive(&messages), 2, 1, 1, 1);
    assert_eq!(
        receive(&messages),
        json!({"version":1,"kind":"result","id":2,"status":"rejected",
            "code":"request_expired","revision":2})
    );
    assert_count_snapshot(&receive(&messages), 2, 1, 1, 1);
    assert_eq!(calls.load(Ordering::Relaxed), 2);

    // Expiring before dispatch must leave this identity available. A fresh
    // request uses the same ID and the last committed revision successfully.
    actor.send(input(1, 1, 2, 2, "fresh operation"));
    assert_eq!(
        receive(&messages),
        json!({"version":1,"kind":"result","id":2,"status":"accepted",
            "code":"memory_accepted","revision":3})
    );
    assert_count_snapshot(&receive(&messages), 3, 1, 2, 2);
    let metrics = actor.metrics();
    assert_eq!(metrics["accepted"], 2);
    assert_eq!(metrics["pipeline"]["input_dequeued"], 3);
    assert_eq!(metrics["application_execution"]["count"], 3);
    assert_eq!(calls.load(Ordering::Relaxed), 3);
    assert!(!close.load(Ordering::Acquire));
    assert_eq!(messages.try_recv(), Err(TryRecvError::Empty));

    actor.stop();
    assert!(close.load(Ordering::Acquire));
    assert_eq!(actor.actor_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.actor_metrics.snapshot().depth, 0);
    drop(messages);
    assert_eq!(actor.outbound_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.outbound_metrics.snapshot().depth, 0);
}

#[test]
fn shutdown_reaches_active_evaluation_and_discards_queued_work_before_join() {
    let calls = Arc::new(AtomicUsize::new(0));
    let evaluations = calls.clone();
    let (entered, evaluation_entered) = mpsc::sync_channel(1);
    let (cancelled, cancellation_observed) = mpsc::sync_channel(1);
    let engine = crate::test_support::engine(
        admitted_package(
            include_str!("../../../../../tests/fixtures/plugins/chat-ts/plugin.json"),
            APPLICATION_SOURCE,
        ),
        None,
        Duration::from_secs(60),
        Arc::new(move |source, raw, signal, _| {
            assert_eq!(source.source, APPLICATION_SOURCE);
            evaluations.fetch_add(1, Ordering::Relaxed);
            let input = parse_json(raw).unwrap();
            if !input["event"].is_null() {
                entered.send(()).unwrap();
                let deadline = Instant::now() + WAIT;
                while !signal.is_cancelled() {
                    assert!(Instant::now() < deadline, "actor stop was not observed");
                    thread::yield_now();
                }
                cancelled.send(()).unwrap();
                return Err("worker_cancelled".into());
            }
            Ok(count_output(&input))
        }),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let (release_evaluation, _released) = mpsc::sync_channel(1);
    let mut actor = RunningActor::new(engine, release_evaluation);
    let (messages, close) = actor.connect(1, 1);
    assert_count_snapshot(&receive(&messages), 1, 1, 0, 0);

    actor.send(input(1, 1, 1, 1, "active operation"));
    evaluation_entered.recv_timeout(WAIT).unwrap();
    actor.send(input(1, 1, 2, 1, "queued operation"));
    assert_eq!(actor.actor_metrics.snapshot().depth, 1);
    actor.shutdown.store(true, Ordering::Release);
    cancellation_observed.recv_timeout(WAIT).unwrap();
    actor.stop();

    assert_eq!(
        receive(&messages),
        json!({"version":1,"kind":"result","id":1,"status":"rejected",
            "code":"server_stopping","revision":1})
    );
    assert_count_snapshot(&receive(&messages), 1, 1, 1, 0);
    assert_eq!(messages.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert!(close.load(Ordering::Acquire));
    let queue = actor.actor_metrics.snapshot();
    assert_eq!(queue.active_queues, 0);
    assert_eq!(queue.depth, 0);
    assert_eq!(queue.discarded, 1);
    drop(messages);
    assert_eq!(actor.outbound_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.outbound_metrics.snapshot().depth, 0);
}
