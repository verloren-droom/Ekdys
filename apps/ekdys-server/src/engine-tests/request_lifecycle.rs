//! Request lifetime checks own no worker and do not replace transport cleanup tests.
use super::*;

#[test]
fn expired_queued_requests_never_evaluate_or_spend_ids_then_a_fresh_request_recovers() {
    let mut engine = engine(false);
    let original = Arc::clone(&engine.evaluate);
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    engine.evaluate = Arc::new(move |source, raw, signal, report| {
        counted.fetch_add(1, Ordering::SeqCst);
        original(source, raw, signal, report)
    });
    let before = (
        engine.state.clone(),
        engine.view.clone(),
        engine.revision(),
        engine.input_revision(),
    );
    let ordinary = input(1, engine.revision(), "queued operation");
    let mut data = parse_json(&ordinary).unwrap();
    data["kind"] = json!("data");
    let publication = json!({"version":1,"kind":"event","id":1,"operation":"publish",
        "key":"1234567890abcdef1234567890abcdef","revision":engine.revision(),
        "inputRevision":engine.input_revision(),"action":"append","value":"queued operation"});
    let lookup = json!({"version":1,"kind":"event","id":1,"operation":"lookup",
        "key":"1234567890abcdef1234567890abcdef"});
    let closed = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let now = Instant::now();
    let expired = RequestControl::new(
        &closed,
        now + Duration::from_secs(60),
        &shutdown,
        now - Duration::from_millis(1),
    );
    for request in [
        ordinary,
        data.to_string(),
        publication.to_string(),
        lookup.to_string(),
    ] {
        assert_eq!(
            engine
                .dispatch_connected("subject:1", &request, &expired)
                .err(),
            Some("request_expired")
        );
        assert_eq!(engine.request_floor("subject:1"), Ok(0));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        (
            engine.state.clone(),
            engine.view.clone(),
            engine.revision(),
            engine.input_revision(),
        ),
        before
    );
    assert!(engine.queue.is_empty() && engine.inflight.is_none());

    let now = Instant::now();
    let fresh = RequestControl::new(
        &closed,
        now + Duration::from_secs(60),
        &shutdown,
        now + REQUEST_TIMEOUT,
    );
    let request = input(1, engine.revision(), "new operation after queue expiry");
    let DispatchResult::Event(commit) = engine
        .dispatch_connected("subject:1", &request, &fresh)
        .unwrap()
    else {
        panic!("fresh ordinary request entered another result domain")
    };
    assert_eq!(commit.revision, 2);
    assert_eq!(engine.state["count"], 1);
    assert_eq!(engine.request_floor("subject:1"), Ok(1));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn in_flight_stops_cancel_cooperative_execution_and_reject_late_success_then_recover() {
    for cause in ["close", "session expiry", "shutdown", "request deadline"] {
        for cooperative in [true, false] {
            let mut engine = engine(false);
            let original = Arc::clone(&engine.evaluate);
            let closed = Arc::new(AtomicBool::new(false));
            let shutdown = Arc::new(AtomicBool::new(false));
            let close_during_call = Arc::clone(&closed);
            let stop_during_call = Arc::clone(&shutdown);
            let observed = Arc::new(AtomicBool::new(false));
            let observed_in_call = Arc::clone(&observed);
            let calls = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&calls);
            engine.evaluate = Arc::new(move |source, raw, signal, report| {
                counted.fetch_add(1, Ordering::SeqCst);
                if parse_json(raw).unwrap()["event"]["value"] == "stopped operation" {
                    assert!(
                        !signal.is_cancelled(),
                        "request stopped before execution began"
                    );
                    if cause == "close" {
                        close_during_call.store(true, Ordering::Release);
                    } else if cause == "shutdown" {
                        stop_during_call.store(true, Ordering::Release);
                    }
                    let observation_deadline = Instant::now() + Duration::from_secs(2);
                    while !signal.is_cancelled() && Instant::now() < observation_deadline {
                        thread::yield_now();
                    }
                    assert!(
                        signal.is_cancelled(),
                        "running evaluation did not observe {cause}"
                    );
                    observed_in_call.store(true, Ordering::Release);
                    if cooperative {
                        return Err("worker_cancelled".into());
                    }
                    // The trusted test evaluator deliberately ignores the stop
                    // and returns an otherwise valid stale state and event.
                }
                original(source, raw, signal, report)
            });
            let before = (
                engine.state.clone(),
                engine.view.clone(),
                engine.revision(),
                engine.input_revision(),
            );
            let now = Instant::now();
            let short = now + Duration::from_millis(40);
            let control = RequestControl::new(
                &closed,
                if cause == "session expiry" {
                    short
                } else {
                    now + Duration::from_secs(60)
                },
                &shutdown,
                if cause == "request deadline" {
                    short
                } else {
                    now + REQUEST_TIMEOUT
                },
            );
            let request = input(1, engine.revision(), "stopped operation");
            let expected = match cause {
                "close" | "session expiry" => "session_closed",
                "shutdown" => "server_stopping",
                _ => "request_expired",
            };
            assert_eq!(
                engine
                    .dispatch_connected("subject:1", &request, &control)
                    .err(),
                Some(expected),
                "{cause}, cooperative={cooperative}"
            );
            assert!(observed.load(Ordering::Acquire));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert_eq!(engine.request_floor("subject:1"), Ok(1));
            assert_eq!(
                (
                    engine.state.clone(),
                    engine.view.clone(),
                    engine.revision(),
                    engine.input_revision(),
                ),
                before,
                "late output committed after {cause}"
            );
            assert!(engine.queue.is_empty() && engine.inflight.is_none());
            assert_eq!(engine.metrics.accepted, 0);

            closed.store(false, Ordering::Release);
            shutdown.store(false, Ordering::Release);
            let now = Instant::now();
            let fresh = RequestControl::new(
                &closed,
                now + Duration::from_secs(60),
                &shutdown,
                now + REQUEST_TIMEOUT,
            );
            let request = input(2, engine.revision(), "new operation after stop");
            let DispatchResult::Event(commit) = engine
                .dispatch_connected("subject:1", &request, &fresh)
                .unwrap()
            else {
                panic!("recovery ordinary request entered another result domain")
            };
            assert_eq!(commit.revision, 2);
            assert_eq!(engine.state["count"], 1);
            assert_eq!(engine.request_floor("subject:1"), Ok(2));
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            assert_eq!(engine.metrics.accepted, 1);
        }
    }
}

#[test]
fn request_stops_refine_only_worker_cancellation_and_preserve_cleanup_and_protocol_failures() {
    for (error, close_during_call, expected) in [
        ("worker_cancelled", true, "session_closed"),
        ("worker_cancelled", false, "worker_cancelled"),
        ("worker_cleanup_failed", true, "worker_cleanup_failed"),
        ("worker_protocol", true, "worker_protocol"),
    ] {
        let mut engine = engine(false);
        let original = Arc::clone(&engine.evaluate);
        let closed = Arc::new(AtomicBool::new(false));
        let close_in_call = Arc::clone(&closed);
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        engine.evaluate = Arc::new(move |source, raw, signal, report| {
            counted.fetch_add(1, Ordering::SeqCst);
            if parse_json(raw).unwrap()["event"]["value"] == "failed operation" {
                if close_during_call {
                    close_in_call.store(true, Ordering::Release);
                    assert!(signal.is_cancelled());
                }
                return Err(error.into());
            }
            original(source, raw, signal, report)
        });
        let shutdown = AtomicBool::new(false);
        let now = Instant::now();
        let control = RequestControl::new(
            &closed,
            now + Duration::from_secs(60),
            &shutdown,
            now + REQUEST_TIMEOUT,
        );
        let request = input(1, engine.revision(), "failed operation");
        assert_eq!(
            engine
                .dispatch_connected("subject:1", &request, &control)
                .err(),
            Some(expected)
        );
        assert_eq!(
            engine.metrics.application_last_error.unwrap().code(),
            expected
        );
        assert_eq!(engine.request_floor("subject:1"), Ok(1));
        assert_eq!(engine.revision(), 1);
        if error == "worker_cleanup_failed" {
            assert_eq!(engine.state, Value::Null);
            assert_eq!(engine.execution_failure(), Some(error));
            assert_eq!(engine.control("unlock authorization"), Err(error));
            assert_eq!(engine.shutdown_extension(), Err(error));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            continue;
        }
        assert_eq!(engine.state["count"], 0);
        assert!(engine.queue.is_empty() && engine.inflight.is_none());

        closed.store(false, Ordering::Release);
        let now = Instant::now();
        let fresh = RequestControl::new(
            &closed,
            now + Duration::from_secs(60),
            &shutdown,
            now + REQUEST_TIMEOUT,
        );
        assert_eq!(
            engine
                .dispatch_connected("subject:1", &request, &fresh)
                .err(),
            Some("request_repeated")
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let request = input(
            2,
            engine.revision(),
            "new operation after execution failure",
        );
        assert!(matches!(
            engine.dispatch_connected("subject:1", &request, &fresh),
            Ok(DispatchResult::Event(_))
        ));
        assert_eq!(engine.state["count"], 1);
        assert_eq!(engine.revision(), 2);
        assert_eq!(engine.request_floor("subject:1"), Ok(2));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            engine.metrics.application_last_error.unwrap().code(),
            expected
        );
    }
}
