use super::*;

fn dependent_extension() -> Package {
    let package = extension();
    let mut manifest = serde_json::to_value(package.manifest()).unwrap();
    manifest["dependencies"] = json!([
        {"name":"dev.test.application","version":"0.1.1","required":true}
    ]);
    admitted_package(&manifest.to_string(), package.source())
}

#[test]
fn provider_restart_rejects_old_delivery_until_explicit_consumer_rebinding() {
    let deferred = DeferredExtension::new();
    let mut engine = crate::test_support::engine(
        application(),
        Some(dependent_extension()),
        Duration::from_secs(900),
        Arc::clone(&deferred.evaluate),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "held extension").unwrap();
    deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let worker = engine.inflight.as_ref().unwrap().thread.thread().id();
    send(&mut engine, 2, "queued extension").unwrap();
    assert_eq!(engine.queue.len(), 1);

    engine.control("stop app").unwrap();
    assert!(engine.queue.is_empty());
    assert_eq!(
        engine.check_extension_access(),
        Err("dependency_unavailable")
    );
    assert_eq!(engine.control("start extension"), Err("plugin_disabled"));
    engine.control("start app").unwrap();
    assert_eq!(
        engine.check_extension_access(),
        Err("dependency_unavailable")
    );
    // Stopping and restarting the provider retains supervision of old work.
    assert_eq!(
        engine.inflight.as_ref().unwrap().thread.thread().id(),
        worker
    );
    send(&mut engine, 3, "app works while consumer is unavailable").unwrap();
    assert_eq!(engine.state["count"], 1);
    assert!(engine.queue.is_empty());
    engine.control("start extension").unwrap();
    deferred.release.send(()).unwrap();
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("stale_ticket")
    );
    assert!(engine.inflight.is_none());
    assert_eq!(engine.state["count"], 1);
    assert_eq!(engine.metrics().extension_committed, 0);

    send(&mut engine, 4, "fresh operation after explicit rebind").unwrap();
    next_extension_result(&mut engine).unwrap();
    assert_eq!(engine.state["count"], 3);
    assert_eq!(engine.metrics().extension_committed, 1);
    assert_eq!(engine.metrics().extension_failed, 1);
    assert!(engine.queue.is_empty());
    engine.shutdown_extension().unwrap();
    assert!(engine.inflight.is_none());
}

#[test]
fn restricted_provider_leaves_optional_extension_installed_and_management_usable() {
    let app = application();
    let extension = dependent_extension();
    let policy = crate::authorization::policy::AuthorizationPolicy::from_value(json!([
        {"id":app.manifest().name,"packageHash":crate::encoding::encode_hex(app.sha256()),"capabilities":[]},
        {"id":extension.manifest().name,"packageHash":crate::encoding::encode_hex(extension.sha256()),
        "capabilities":EXTENSION_CAPS}
    ]))
    .unwrap();
    let mut engine = Engine::new(
        app,
        Some(extension),
        Duration::from_secs(900),
        evaluator(),
        crate::test_support::subject_ids(),
        policy,
        StartupAuthorization::Approved,
    )
    .unwrap();
    assert_eq!(engine.view().err(), Some("policy_denied"));
    assert_eq!(
        engine.host.status("dev.test.extension").unwrap().state,
        PluginState::Installed
    );
    assert_eq!(engine.control("start extension"), Err("policy_denied"));
    assert!(engine.status().is_ok());
    assert!(engine.inflight.is_none());
    engine.shutdown_extension().unwrap();
}

#[cfg(all(feature = "sqlcipher", unix))]
#[test]
fn optional_provider_authorization_changes_cancel_obsolete_work_and_preserve_fresh_queue() {
    for dependent in [false, true] {
        for capability in [Capability::StorageRead, Capability::StorageWrite] {
            for change in ["approve", "revoke", "restrict"] {
                let deferred = DeferredExtension::new();
                let app = application();
                let mut manifest = app.manifest().clone();
                for capability in [Capability::StorageRead, Capability::StorageWrite] {
                    manifest.permissions.push(ekdys_core::Permission {
                        capability,
                        scope: "self".into(),
                        purpose: "Private synthetic storage".into(),
                        required: false,
                    });
                }
                let app =
                    admitted_package(&serde_json::to_string(&manifest).unwrap(), app.source());
                let consumer = if dependent {
                    dependent_extension()
                } else {
                    extension()
                };
                let mut engine = crate::test_support::engine(
                    app,
                    Some(consumer),
                    Duration::from_secs(900),
                    Arc::clone(&deferred.evaluate),
                    crate::test_support::subject_ids(),
                )
                .unwrap();
                engine.approve_application(capability).unwrap();
                if dependent {
                    engine.control("start extension").unwrap();
                }
                send(&mut engine, 1, "old in-flight operation").unwrap();
                deferred
                    .started
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap();
                send(&mut engine, 2, "old queued operation").unwrap();
                let worker = engine.inflight.as_ref().unwrap().thread.thread().id();
                let state = engine.state.clone();
                let revisions = (engine.revision(), engine.input_revision());
                let unchanged = crate::test_support::authorization_policy(
                    &engine.app,
                    engine.extension.as_deref(),
                );
                engine.apply_authorization(unchanged).unwrap();
                assert_eq!(
                    engine.approve_application(Capability::Echo),
                    Err("invalid_application_capability")
                );
                assert_eq!(engine.queue.len(), 1);
                assert!(
                    !engine
                        .inflight
                        .as_ref()
                        .unwrap()
                        .cancellation
                        .is_cancelled()
                );

                match change {
                    "approve" => engine.approve_application(capability).unwrap(),
                    "revoke" => {
                        assert_eq!(
                            engine.revoke_application(capability),
                            Ok(ControlEffect::Unchanged)
                        );
                    }
                    _ => {
                        let allowed = engine
                            .app
                            .manifest()
                            .permissions
                            .iter()
                            .map(|permission| permission.capability)
                            .filter(|allowed| *allowed != capability)
                            .collect::<Vec<_>>();
                        let consumer = engine.extension.as_ref().unwrap();
                        let policy =
                            crate::authorization::policy::AuthorizationPolicy::from_value(json!([
                                {"id":engine.app.manifest().name,
                                 "packageHash":crate::encoding::encode_hex(engine.app.sha256()),
                                 "capabilities":allowed},
                                {"id":consumer.manifest().name,
                                 "packageHash":crate::encoding::encode_hex(consumer.sha256()),
                                 "capabilities":EXTENSION_CAPS}
                            ]))
                            .unwrap();
                        assert_eq!(
                            engine.apply_authorization(policy),
                            Ok(ControlEffect::Unchanged)
                        );
                    }
                }
                assert_eq!(engine.state, state);
                assert_eq!((engine.revision(), engine.input_revision()), revisions);
                assert!(engine.view().is_ok());
                assert!(engine.queue.is_empty());
                assert_eq!(engine.metrics().extension_failed, 1);
                assert_eq!(
                    engine.metrics().extension_last_error.unwrap().code(),
                    "stale_ticket"
                );
                assert_eq!(
                    engine.inflight.as_ref().unwrap().thread.thread().id(),
                    worker
                );
                assert!(
                    engine
                        .inflight
                        .as_ref()
                        .unwrap()
                        .cancellation
                        .is_cancelled()
                );
                if dependent {
                    assert_eq!(
                        engine.check_extension_access(),
                        Err("dependency_unavailable")
                    );
                    engine.control("start extension").unwrap();
                } else {
                    assert!(engine.check_extension_access().is_ok());
                    assert_eq!(
                        engine.control("start extension"),
                        Err("extension_already_running")
                    );
                }
                send(&mut engine, 3, "new operation behind cancelled owner").unwrap();
                assert!(engine.poll_extension().is_none());
                assert_eq!(engine.queue.len(), 1);
                assert_eq!(engine.metrics().extension_failed, 1);
                assert_eq!(
                    engine.inflight.as_ref().unwrap().thread.thread().id(),
                    worker
                );
                deferred.release.send(()).unwrap();
                assert_eq!(
                    next_extension_result(&mut engine).err(),
                    Some("stale_ticket")
                );
                next_extension_result(&mut engine).unwrap();
                assert_eq!(engine.state["count"], 4);
                assert_eq!(engine.metrics().extension_failed, 2);
                assert_eq!(engine.metrics().extension_committed, 1);
                assert!(engine.queue.is_empty());
                engine.shutdown_extension().unwrap();
                assert!(engine.inflight.is_none());
            }
        }
    }
}

#[test]
fn expiry_cancels_existing_delivery_before_completion_and_recovery_keeps_new_work() {
    for provider_expires in [false, true] {
        let deferred = DeferredExtension::new();
        let mut engine = crate::test_support::engine(
            application(),
            Some(dependent_extension()),
            Duration::from_secs(900),
            Arc::clone(&deferred.evaluate),
            crate::test_support::subject_ids(),
        )
        .unwrap();
        let (id, capability) = if provider_expires {
            ("dev.test.application", Capability::AppHandle)
        } else {
            ("dev.test.extension", Capability::EventRead)
        };
        engine
            .host
            .decide(id, capability, Consent::Allow, Duration::from_secs(1))
            .unwrap();
        engine.host.enable("dev.test.extension").unwrap();
        send(&mut engine, 1, "live operation before natural expiry").unwrap();
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        send(&mut engine, 2, "queued before natural expiry").unwrap();
        let worker = engine.inflight.as_ref().unwrap().thread.thread().id();
        let deadline = Instant::now() + Duration::from_secs(3);
        while engine.check_extension_access().is_ok() {
            assert!(Instant::now() < deadline, "grant did not expire");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(
            !engine
                .inflight
                .as_ref()
                .unwrap()
                .cancellation
                .is_cancelled()
        );
        assert!(engine.poll_extension().is_none());
        assert!(engine.queue.is_empty());
        assert_eq!(engine.metrics().extension_failed, 1);
        assert_eq!(
            engine.metrics().extension_last_error.unwrap().code(),
            "permission_denied"
        );
        assert!(
            engine
                .inflight
                .as_ref()
                .unwrap()
                .cancellation
                .is_cancelled()
        );
        assert_eq!(
            engine.inflight.as_ref().unwrap().thread.thread().id(),
            worker
        );
        if provider_expires {
            assert_eq!(
                engine.check_extension_access(),
                Err("dependency_unavailable")
            );
            engine.approve_application(Capability::AppHandle).unwrap();
            engine.control("start extension").unwrap();
        } else {
            assert_eq!(engine.check_extension_access(), Err("permission_denied"));
            engine.approve_extension(Capability::EventRead).unwrap();
        }
        send(&mut engine, 3, "fresh operation after explicit recovery").unwrap();
        assert!(engine.poll_extension().is_none());
        assert_eq!(engine.queue.len(), 1);
        assert_eq!(engine.metrics().extension_failed, 1);
        deferred.release.send(()).unwrap();
        assert_eq!(
            next_extension_result(&mut engine).err(),
            Some("stale_ticket")
        );
        next_extension_result(&mut engine).unwrap();
        assert_eq!(engine.state["count"], 4);
        assert_eq!(engine.metrics().extension_failed, 2);
        assert_eq!(engine.metrics().extension_committed, 1);
        engine.shutdown_extension().unwrap();
        assert!(engine.inflight.is_none());
    }
}
