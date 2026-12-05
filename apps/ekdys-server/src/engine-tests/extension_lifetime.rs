use super::*;

#[test]
fn expired_delivery_is_cancelled_joined_and_new_events_recover() {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let base = independent_evaluator();
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancelled, report| {
        if source.source != "application" && observed.fetch_add(1, Ordering::SeqCst) == 0 {
            let watchdog = Instant::now() + Duration::from_secs(2);
            while !cancelled.is_cancelled() {
                assert!(
                    Instant::now() < watchdog,
                    "original delivery deadline was lost"
                );
                thread::sleep(Duration::from_millis(1));
            }
            return Err("worker_cancelled".into());
        }
        base(source, input, cancelled, report)
    });
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "bounded lifetime").unwrap();
    let revision = engine.revision();
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("extension_expired")
    );
    assert_eq!(engine.revision(), revision);
    assert_eq!(engine.state["count"], 1);
    assert!(engine.inflight.is_none() && engine.queue.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    send(&mut engine, 2, "fresh independent deadline").unwrap();
    next_extension_result(&mut engine).unwrap();
    assert_eq!(engine.metrics().extension_committed, 1);
    engine.shutdown_extension().unwrap();
}

#[test]
fn expiry_prunes_only_obsolete_work_and_late_success_cannot_commit() {
    let deferred = DeferredExtension::new();
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        Arc::clone(&deferred.evaluate),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "held old owner").unwrap();
    deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    send(&mut engine, 2, "expired queued event").unwrap();
    engine.inflight.as_mut().unwrap().delivery.deadline = Instant::now();
    engine.queue.front_mut().unwrap().deadline = Instant::now();
    let cancellation = engine.inflight.as_ref().unwrap().cancellation.clone();
    let owner = engine.inflight.as_ref().unwrap().thread.thread().id();
    // New admission reuses pruning before capacity checks and keeps its own owner.
    send(&mut engine, 3, "legal queued event").unwrap();
    assert!(cancellation.is_cancelled());
    assert_eq!(engine.queue.len(), 1);
    let original_deadline = engine.queue.front().unwrap().deadline;
    assert_eq!(
        engine.inflight.as_ref().unwrap().thread.thread().id(),
        owner
    );
    assert_eq!(engine.metrics().extension_failed, 1);
    let revision = engine.revision();
    deferred.release.send(()).unwrap();
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("extension_expired")
    );
    assert_eq!(engine.revision(), revision);
    assert_eq!(
        engine.inflight.as_ref().unwrap().delivery.deadline,
        original_deadline
    );
    next_extension_result(&mut engine).unwrap();
    let next = deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    assert_eq!(next["payload"]["count"], 3);
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(engine.metrics().extension_failed, 2);
    assert_eq!(engine.metrics().extension_committed, 1);
    assert!(engine.inflight.is_none() && engine.queue.is_empty());
    engine.shutdown_extension().unwrap();
}

#[test]
fn invoked_application_uses_original_delivery_deadline_and_preserves_cleanup_error() {
    for outcome in ["worker_cancelled", "late_success", "worker_cleanup_failed"] {
        let held = Arc::new(AtomicBool::new(true));
        let gate = Arc::clone(&held);
        let base = independent_evaluator();
        let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancelled, report| {
            if source.source == "application"
                && parse_json(input).unwrap()["event"]["kind"] == "invoke"
                && gate.swap(false, Ordering::SeqCst)
            {
                let watchdog = Instant::now() + Duration::from_secs(2);
                while !cancelled.is_cancelled() {
                    assert!(
                        Instant::now() < watchdog,
                        "invocation refreshed the delivery deadline"
                    );
                    thread::sleep(Duration::from_millis(1));
                }
                if outcome != "late_success" {
                    return Err(outcome.into());
                }
            }
            base(source, input, cancelled, report)
        });
        let mut engine = crate::test_support::engine(
            application(),
            Some(extension()),
            Duration::from_secs(900),
            evaluate,
            crate::test_support::subject_ids(),
        )
        .unwrap();
        send(&mut engine, 1, "invocation shares lifetime").unwrap();
        engine.inflight.as_mut().unwrap().delivery.deadline =
            Instant::now() + Duration::from_millis(50);
        let revision = engine.revision();
        let expected = if outcome == "worker_cleanup_failed" {
            outcome
        } else {
            "extension_expired"
        };
        assert_eq!(next_extension_result(&mut engine).err(), Some(expected));
        assert!(!held.load(Ordering::SeqCst));
        assert_eq!(engine.revision(), revision);
        if outcome == "worker_cleanup_failed" {
            assert_eq!(engine.state, Value::Null);
            assert_eq!(engine.control("unlock authorization"), Err(outcome));
            assert_eq!(engine.shutdown_extension(), Err(outcome));
            continue;
        }
        assert_eq!(engine.state["count"], 1);
        assert!(engine.inflight.is_none() && engine.queue.is_empty());
        send(&mut engine, 2, "legal recovery").unwrap();
        next_extension_result(&mut engine).unwrap();
        assert_eq!(engine.metrics().extension_committed, 1);
        engine.shutdown_extension().unwrap();
    }
}
