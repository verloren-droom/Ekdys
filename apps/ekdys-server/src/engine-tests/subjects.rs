use super::*;

#[test]
fn configured_subjects_preserve_sources_floors_and_recovery_when_startup_order_changes() {
    for subjects in [
        ["subject:alice", "subject:bob"],
        ["subject:bob", "subject:alice"],
    ] {
        let application_events = Arc::new(Mutex::new(Vec::new()));
        let extension_events = Arc::new(Mutex::new(Vec::new()));
        let inputs = Arc::clone(&application_events);
        let deliveries = Arc::clone(&extension_events);
        let evaluate: Arc<Evaluation> = Arc::new(move |source, raw, _, report| {
            let event = parse_json(raw).unwrap()["event"].clone();
            report.elapsed_us = Some(if source.source == "application" && !event.is_null() {
                100
            } else {
                10
            });
            if source.source == "application" {
                if !event.is_null() {
                    inputs.lock().unwrap().push(event);
                }
                Ok(application_output(raw))
            } else {
                deliveries.lock().unwrap().push(event);
                Ok(json!({"eventVersion":1,"invocation":null}).to_string())
            }
        });
        let mut engine = crate::test_support::engine(
            application(),
            Some(extension()),
            Duration::from_secs(900),
            evaluate,
            subjects.map(str::to_owned),
        )
        .unwrap();
        for (index, expected) in subjects.iter().enumerate() {
            assert_eq!(engine.subject_id(index as u8 + 1), Ok(*expected));
        }
        for invalid in [0, 3, u8::MAX] {
            assert_eq!(engine.subject_id(invalid), Err("invalid_subject"));
        }
        let alice_connection = AtomicBool::new(false);
        let bob_connection = AtomicBool::new(false);
        let expires = Instant::now() + Duration::from_secs(30);
        for (subject, request, connection, value) in [
            (
                "subject:alice",
                7,
                &alice_connection,
                "alice first operation",
            ),
            ("subject:bob", 3, &bob_connection, "bob first operation"),
        ] {
            let revision = engine.revision();
            engine
                .dispatch_connected(
                    subject,
                    &input(request, revision, value),
                    &RequestControl::new(
                        connection,
                        expires,
                        &AtomicBool::new(false),
                        Instant::now() + Duration::from_secs(1),
                    ),
                )
                .unwrap();
            assert!(drain(&mut engine).is_empty());
        }
        assert_eq!(engine.state["count"], 2);
        assert_eq!(engine.request_floor("subject:alice"), Ok(7));
        assert_eq!(engine.request_floor("subject:bob"), Ok(3));

        let mut forged = parse_json(&input(8, engine.revision(), "forged source")).unwrap();
        forged["source"] = json!("subject:bob");
        assert_eq!(
            engine.dispatch("subject:alice", &forged.to_string()).err(),
            Some("invalid_input")
        );
        for unknown in ["subject:1", "subject:missing", "dev.test.extension"] {
            assert_eq!(engine.request_floor(unknown), Err("invalid_subject"));
            assert_eq!(
                engine
                    .dispatch(unknown, &input(1, engine.revision(), "unknown"))
                    .err(),
                Some("invalid_subject")
            );
        }
        assert_eq!(engine.state["count"], 2);
        assert_eq!(engine.request_floor("subject:alice"), Ok(7));
        assert_eq!(engine.request_floor("subject:bob"), Ok(3));

        // Transport revocation closes the captured connection. A fresh session
        // for the same stable identity continues its original request sequence.
        alice_connection.store(true, Ordering::Release);
        assert_eq!(
            engine
                .dispatch_connected(
                    "subject:alice",
                    &input(8, engine.revision(), "old session"),
                    &RequestControl::new(
                        &alice_connection,
                        expires,
                        &AtomicBool::new(false),
                        Instant::now() + Duration::from_secs(1),
                    ),
                )
                .err(),
            Some("session_closed")
        );
        assert_eq!(engine.request_floor("subject:alice"), Ok(7));
        engine
            .dispatch_connected(
                "subject:bob",
                &input(4, engine.revision(), "bob stays active"),
                &RequestControl::new(
                    &bob_connection,
                    expires,
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(1),
                ),
            )
            .unwrap();
        assert!(drain(&mut engine).is_empty());
        let fresh_alice_connection = AtomicBool::new(false);
        engine
            .dispatch_connected(
                "subject:alice",
                &input(8, engine.revision(), "alice explicit recovery"),
                &RequestControl::new(
                    &fresh_alice_connection,
                    expires,
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(1),
                ),
            )
            .unwrap();
        assert!(drain(&mut engine).is_empty());
        assert_eq!(engine.request_floor("subject:alice"), Ok(8));
        assert_eq!(engine.request_floor("subject:bob"), Ok(4));
        assert_eq!(engine.state["count"], 4);
        assert_eq!(
            engine
                .dispatch("subject:alice", &input(8, engine.revision(), "replay"))
                .err(),
            Some("request_repeated")
        );
        let expected = [
            "subject:alice",
            "subject:bob",
            "subject:bob",
            "subject:alice",
        ];
        let inputs = application_events.lock().unwrap();
        let deliveries = extension_events.lock().unwrap();
        assert_eq!(inputs.len(), expected.len());
        assert_eq!(deliveries.len(), expected.len());
        for ((input, delivery), subject) in inputs.iter().zip(deliveries.iter()).zip(expected) {
            assert_eq!(input["source"], subject);
            assert_eq!(delivery["source"], "dev.test.application");
            assert_eq!(delivery["actor"], subject);
        }
        let observations = serde_json::to_value(engine.executions()).unwrap();
        assert_eq!(observations["samples"][0]["subject"], "subject:alice");
        assert_eq!(observations["samples"][1]["subject"], "subject:bob");
        assert_eq!(engine.metrics().accepted, 4);
        engine.shutdown_extension().unwrap();
        assert!(engine.queue.is_empty());
        assert!(engine.inflight.is_none());
    }
}

#[test]
fn invalid_subject_bindings_reject_before_execution_then_corrected_startup_works() {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let evaluate: Arc<Evaluation> = Arc::new(move |_, raw, _, _| {
        observed.fetch_add(1, Ordering::Relaxed);
        Ok(application_output(raw))
    });
    for subjects in [
        vec![],
        (0..=u8::MAX).map(|i| format!("subject:{i}")).collect(),
        vec![
            "subject:alice".into(),
            "subject:bob".into(),
            "subject:alice".into(),
        ],
        vec!["subject:alice".into(), "dev.test.extension".into()],
        vec!["subject:alice".into(), "subject:".into()],
        vec![
            "subject:alice".into(),
            format!("subject:{}", "b".repeat(57)),
        ],
    ] {
        assert_eq!(
            crate::test_support::engine(
                application(),
                None,
                Duration::from_secs(900),
                Arc::clone(&evaluate),
                subjects,
            )
            .err()
            .map(ServerError::code),
            Some("invalid_subject")
        );
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }
    let mut engine = crate::test_support::engine(
        application(),
        None,
        Duration::from_secs(900),
        evaluate,
        ["subject:bob".into(), "subject:alice".into()],
    )
    .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(engine.subject_id(1), Ok("subject:bob"));
    engine
        .dispatch("subject:alice", &input(1, 1, "corrected startup"))
        .unwrap();
    assert_eq!(engine.state["count"], 1);
    assert_eq!(engine.request_floor("subject:alice"), Ok(1));
    assert_eq!(engine.request_floor("subject:bob"), Ok(0));
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[test]
fn request_floors_follow_the_complete_startup_roster() {
    for count in [1, 3, u8::MAX] {
        let subjects = (1..=count)
            .map(|id| format!("subject:{id}"))
            .collect::<Vec<_>>();
        let mut engine = crate::test_support::engine(
            application(),
            None,
            Duration::from_secs(60),
            Arc::new(|_, raw, _, _| Ok(application_output(raw))),
            subjects.clone(),
        )
        .unwrap();
        assert_eq!(engine.subject_count(), subjects.len());
        assert_eq!(engine.subject_id(0), Err("invalid_subject"));
        let last = engine.subject_id(count).unwrap().to_owned();
        engine
            .dispatch(&last, &input(7, engine.revision(), "only the last subject"))
            .unwrap();
        for subject in subjects {
            assert_eq!(
                engine.request_floor(&subject),
                Ok(if subject == last { 7 } else { 0 })
            );
        }
    }
}
