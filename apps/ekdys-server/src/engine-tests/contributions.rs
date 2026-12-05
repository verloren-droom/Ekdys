use super::*;

#[test]
fn absent_and_empty_subscriptions_never_start_an_implicit_consumer() {
    for explicit_empty in [false, true] {
        let package = extension();
        let mut manifest = serde_json::to_value(package.manifest()).unwrap();
        if explicit_empty {
            manifest["contributions"] = json!([]);
        } else {
            manifest.as_object_mut().unwrap().remove("contributions");
        }
        let mut engine = crate::test_support::engine(
            application(),
            Some(admitted_package(&manifest.to_string(), package.source())),
            Duration::from_secs(900),
            evaluator(),
            crate::test_support::subject_ids(),
        )
        .unwrap();
        for id in 1..=12 {
            send(&mut engine, id, "application remains usable").unwrap();
        }
        engine.control("stop extension").unwrap();
        engine.control("start extension").unwrap();
        send(&mut engine, 13, "restart does not invent a subscription").unwrap();
        assert_eq!(engine.state["count"], 13);
        assert!(engine.inflight.is_none());
        assert!(engine.queue.is_empty());
        assert_eq!(engine.metrics().extension_committed, 0);
        assert_eq!(engine.metrics().extension_failed, 0);
        assert_eq!(engine.metrics().extension_dropped, 0);
        assert_eq!(engine.metrics().extension_queue_peak, 0);
    }
}

#[test]
fn exact_topics_filter_before_queue_admission_and_keep_current_authorization() {
    let package = extension();
    let mut manifest = serde_json::to_value(package.manifest()).unwrap();
    manifest["contributions"] = json!([
        {"type":"event.subscription","id":"on-changed","topic":"changed"},
        {"type":"event.subscription","id":"on-saved","topic":"saved"}
    ]);
    let deferred = DeferredExtension::new();
    let base = Arc::clone(&deferred.evaluate);
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancellation, report| {
        let raw = base(source, input, cancellation, report)?;
        let input = parse_json(input).unwrap();
        if source.source != "application" || input["event"]["kind"] != "input" {
            return Ok(raw);
        }
        let mut output = parse_json(&raw).unwrap();
        output["events"][0]["topic"] = input["event"]["value"].clone();
        Ok(output.to_string())
    });
    let mut engine = crate::test_support::engine(
        application(),
        Some(admitted_package(&manifest.to_string(), package.source())),
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "changed").unwrap();
    assert_eq!(
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap()["topic"],
        "changed"
    );
    let owner = engine.inflight.as_ref().unwrap().thread.thread().id();
    let cancellation = engine.inflight.as_ref().unwrap().cancellation.clone();
    for id in 2..=13 {
        let topic = ["change", "changed-more", "saved-more", "unrelated"][(id as usize) % 4];
        send(&mut engine, id, topic).unwrap();
    }
    assert!(engine.queue.is_empty());
    assert_eq!(engine.metrics().extension_dropped, 0);
    assert_eq!(engine.metrics().extension_queue_peak, 1);
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));
    send(&mut engine, 14, "saved").unwrap();
    assert_eq!(engine.queue.len(), 1);

    engine.control("revoke read").unwrap();
    assert!(cancellation.is_cancelled());
    assert!(engine.queue.is_empty());
    engine.approve_extension(Capability::EventRead).unwrap();
    engine.control("start extension").unwrap();
    send(&mut engine, 15, "unrelated").unwrap();
    assert!(engine.queue.is_empty());
    send(&mut engine, 16, "saved").unwrap();
    assert_eq!(engine.queue.len(), 1);
    assert_eq!(
        engine.inflight.as_ref().unwrap().thread.thread().id(),
        owner
    );
    let state = engine.state.clone();
    deferred.release.send(()).unwrap();
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("stale_ticket")
    );
    assert_eq!(engine.state, state);
    next_extension_result(&mut engine).unwrap();
    assert_eq!(
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap()["topic"],
        "saved"
    );
    assert_eq!(engine.state["count"], 17);
    assert_eq!(engine.metrics().extension_committed, 1);
    assert!(engine.inflight.is_none());
    assert!(engine.queue.is_empty());
    engine.shutdown_extension().unwrap();
}
