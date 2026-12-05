use super::*;

#[test]
fn failed_child_cleanup_cannot_be_cleared_or_launch_queued_work() {
    for stage in ["application", "extension", "invocation"] {
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&calls);
        let base = independent_evaluator();
        let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancelled, report| {
            observed.fetch_add(1, Ordering::SeqCst);
            let input_value = parse_json(input).unwrap();
            let kind = input_value["event"]["kind"].as_str();
            if (stage == "application" && kind == Some("input"))
                || (stage == "extension" && source.source == "extension")
                || (stage == "invocation" && kind == Some("invoke"))
            {
                Err("worker_cleanup_failed".into())
            } else {
                base(source, input, cancelled, report)
            }
        });
        let mut engine = crate::test_support::engine(
            application(),
            Some(extension()),
            Duration::from_secs(900),
            evaluate,
            crate::test_support::subject_ids(),
        )
        .unwrap();
        let result = send(&mut engine, 1, "cleanup failure");
        if stage == "application" {
            assert_eq!(result.err(), Some("worker_cleanup_failed"));
        } else {
            result.unwrap();
            // The old implementation started this queued event after the error.
            send(&mut engine, 2, "must never start").unwrap();
            assert_eq!(
                next_extension_result(&mut engine).err(),
                Some("worker_cleanup_failed")
            );
        }
        let calls_after_failure = calls.load(Ordering::SeqCst);
        assert!(engine.queue.is_empty() && engine.inflight.is_none());
        assert_eq!(engine.execution_failure(), Some("worker_cleanup_failed"));
        assert_eq!(engine.state, Value::Null);
        assert!(engine.view.is_none());
        assert_eq!(engine.view().err(), Some("authorization_locked"));
        for command in ["unlock authorization", "start app", "start extension"] {
            assert_eq!(engine.control(command), Err("worker_cleanup_failed"));
        }
        assert_eq!(
            engine.approve_application(Capability::AppHandle),
            Err("worker_cleanup_failed")
        );
        assert_eq!(
            engine.approve_extension(Capability::EventRead),
            Err("worker_cleanup_failed")
        );
        assert!(send(&mut engine, 3, "cannot revive old owner").is_err());
        assert_eq!(engine.shutdown_extension(), Err("worker_cleanup_failed"));
        assert_eq!(engine.shutdown_extension(), Err("worker_cleanup_failed"));
        assert_eq!(calls.load(Ordering::SeqCst), calls_after_failure);
    }
}

/// Qualification uses the production SDK-built packages and an explicitly
/// selected worker. The caller verifies its signature before invoking this test.
#[cfg(unix)]
#[test]
#[ignore = "requires an explicitly selected and qualified execution target"]
fn sdk_packages_complete_consent_fault_reclamation_and_recovery() {
    use std::path::{Path, PathBuf};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let app_path = root.join("tests/fixtures/plugins/chat-ts");
    let ext_path = root.join("tests/fixtures/plugins/autoreply-ts");
    let app = ekdys_package::Package::read(&app_path).unwrap();
    let extension = ekdys_package::Package::read(&ext_path).unwrap();
    let policy = crate::test_support::authorization_policy(&app, Some(&extension));
    let worker = PathBuf::from(std::env::var_os("EKDYS_STORAGE_TEST_WORKER").unwrap());
    assert!(worker.is_absolute() && worker.is_file());
    let reclaimed = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&reclaimed);
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancellation, report| {
        let result = ekdys_executor::execute(
            ekdys_executor::WorkerCommand::new(&worker),
            source,
            input,
            Duration::from_secs(1),
            cancellation,
            report,
        );
        assert!(report.cleanup_finished_us.is_some());
        observed.fetch_add(1, Ordering::SeqCst);
        result.map_err(ServerError::from)
    });
    let mut engine = Engine::new(
        app,
        Some(extension),
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
        policy,
        StartupAuthorization::AwaitingConsent,
    )
    .unwrap();
    assert_eq!(reclaimed.load(Ordering::SeqCst), 0);
    assert_eq!(engine.control("start app"), Err("permission_denied"));
    engine.approve_application(Capability::AppHandle).unwrap();
    engine.control("start app").unwrap();
    assert_eq!(engine.control("start extension"), Err("permission_denied"));
    for capability in EXTENSION_CAPS {
        engine.approve_extension(capability).unwrap();
    }
    engine.control("start extension").unwrap();
    let mut id = 0;
    let dispatch = |engine: &mut Engine, id: &mut u64, value: &str| {
        *id += 1;
        engine.dispatch(
            "subject:1",
            &json!({"version":1,"kind":"input","id":*id,
            "revision":engine.revision(),"inputRevision":engine.input_revision(),
            "action":"send","value":value})
            .to_string(),
        )
    };
    for _ in 0..32 {
        dispatch(&mut engine, &mut id, "SDK synthetic message").unwrap();
        next_extension_result(&mut engine).unwrap();
        assert_eq!(
            engine.view().unwrap()["items"]
                .as_array()
                .unwrap()
                .len()
                .min(2),
            2
        );
        // A real plugin domain fault leaves the accepted revision intact and
        // the executor explicitly confirms cleanup before allowing recovery.
        let revision = engine.revision();
        assert_eq!(
            dispatch(&mut engine, &mut id, "   ").err(),
            Some("script_execution")
        );
        assert_eq!(engine.revision(), revision);
        assert!(engine.execution_failure().is_none());
        engine.control("revoke read").unwrap();
        dispatch(
            &mut engine,
            &mut id,
            "application works while consumer denied",
        )
        .unwrap();
        assert!(engine.inflight.is_none() && engine.queue.is_empty());
        engine.approve_extension(Capability::EventRead).unwrap();
        engine.control("start extension").unwrap();
        dispatch(&mut engine, &mut id, "new explicitly approved delivery").unwrap();
        next_extension_result(&mut engine).unwrap();
        engine.control("stop app").unwrap();
        engine.control("start app").unwrap();
        assert_eq!(
            engine.check_extension_access(),
            Err("dependency_unavailable")
        );
        dispatch(
            &mut engine,
            &mut id,
            "provider restored before consumer rebind",
        )
        .unwrap();
        assert!(engine.inflight.is_none() && engine.queue.is_empty());
        engine.control("start extension").unwrap();
        assert!(engine.check_extension_access().is_ok());
    }
    engine.control("lock authorization").unwrap();
    assert_eq!(engine.view().err(), Some("authorization_locked"));
    engine.control("unlock authorization").unwrap();
    assert_eq!(engine.control("start app"), Err("permission_denied"));
    engine.approve_application(Capability::AppHandle).unwrap();
    engine.control("start app").unwrap();
    for capability in EXTENSION_CAPS {
        engine.approve_extension(capability).unwrap();
    }
    engine.control("start extension").unwrap();
    dispatch(&mut engine, &mut id, "final legal recovery").unwrap();
    next_extension_result(&mut engine).unwrap();
    engine.shutdown_extension().unwrap();
    assert!(engine.inflight.is_none() && engine.queue.is_empty());
    assert_eq!(engine.metrics().extension_committed, 65);
    assert_eq!(engine.metrics().extension_failed, 0);
    println!(
        "m3_sdk_lifecycle {}",
        json!({"cycles":32,"reclaimed":reclaimed.load(Ordering::SeqCst),
        "request_floor":engine.request_floor("subject:1").unwrap(),"extension_committed":65,
        "queue_remaining":engine.queue.len(),"inflight_remaining":engine.metrics().extension_inflight})
    );
}
