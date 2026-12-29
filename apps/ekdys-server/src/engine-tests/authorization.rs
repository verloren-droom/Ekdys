use super::*;
use crate::authorization::policy::AuthorizationPolicy;

#[cfg(not(all(feature = "sqlcipher", unix)))]
#[test]
fn default_build_rejects_declared_storage_then_original_application_continues() {
    let mut original = engine(false);
    send(
        &mut original,
        1,
        "ordinary application before unavailable storage",
    )
    .unwrap();
    let state = original.state.clone();
    let app = application();
    let mut manifest = app.manifest().clone();
    manifest.permissions.push(ekdys_core::Permission {
        capability: Capability::StorageRead,
        scope: "self".into(),
        purpose: "Read private synthetic records".into(),
        required: false,
    });
    let manifest = serde_json::to_string(&manifest).unwrap();
    let storage_app = admitted_package(&manifest, app.source());
    let policy = crate::test_support::authorization_policy(&storage_app, None);
    assert_eq!(
        Engine::new(
            storage_app,
            None,
            Duration::from_secs(900),
            evaluator(),
            crate::test_support::subject_ids(),
            policy,
            StartupAuthorization::Approved,
        )
        .err()
        .map(|error| error.code()),
        Some("invalid_application_package")
    );
    assert_eq!(original.state, state);
    send(
        &mut original,
        2,
        "ordinary application after unavailable storage",
    )
    .unwrap();
    assert_eq!(original.state["count"], 2);
}

#[test]
fn awaiting_consent_starts_without_grants_and_single_capability_revoke_preserves_application() {
    let app = application();
    let extension = extension();
    let policy = crate::test_support::authorization_policy(&app, Some(&extension));
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let evaluate = evaluator();
    let mut engine = Engine::new(
        app,
        Some(extension),
        Duration::from_secs(900),
        Arc::new(move |source, input, cancellation, report| {
            observed.fetch_add(1, Ordering::SeqCst);
            evaluate(source, input, cancellation, report)
        }),
        crate::test_support::subject_ids(),
        policy,
        StartupAuthorization::AwaitingConsent,
    )
    .unwrap();
    assert!(!engine.host.authorization_locked());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!((engine.revision(), engine.input_revision()), (0, 0));
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert_eq!(engine.control("start app"), Err("permission_denied"));
    assert_eq!(engine.control("start extension"), Err("plugin_disabled"));
    for id in ["dev.test.application", "dev.test.extension"] {
        assert_eq!(
            engine.host.status(id).unwrap().state,
            PluginState::Installed
        );
    }
    engine.approve_application(Capability::AppHandle).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    engine.control("start app").unwrap();
    for capability in EXTENSION_CAPS {
        engine.approve_extension(capability).unwrap();
    }
    engine.control("start extension").unwrap();
    send(&mut engine, 1, "fresh consent enables a new operation").unwrap();
    assert!(drain(&mut engine).into_iter().all(|result| result.is_ok()));
    let state = engine.state.clone();
    let view = engine.view().unwrap().clone();
    let revisions = (engine.revision(), engine.input_revision());
    let app_ticket = engine
        .host
        .begin_call("dev.test.application", Capability::AppHandle)
        .unwrap();
    let extension_ticket = engine
        .host
        .begin_call("dev.test.extension", Capability::EventRead)
        .unwrap();

    assert_eq!(engine.control("revoke read"), Ok(ControlEffect::Unchanged));
    assert_eq!(engine.state, state);
    assert_eq!(engine.view().unwrap(), &view);
    assert_eq!((engine.revision(), engine.input_revision()), revisions);
    engine
        .host
        .validate_call("dev.test.application", &app_ticket, Capability::AppHandle)
        .unwrap();
    assert_eq!(
        engine
            .host
            .validate_call(
                "dev.test.extension",
                &extension_ticket,
                Capability::EventRead
            )
            .err(),
        Some(ekdys_core::HostError::StaleTicket)
    );
    assert_eq!(engine.control("start extension"), Err("permission_denied"));
    send(&mut engine, 2, "application survives extension-only denial").unwrap();

    // A fresh decision can restore this user-revoked capability because the
    // independently signed deployment ceiling was never lowered by the denial.
    engine.approve_extension(Capability::EventRead).unwrap();
    engine.control("start extension").unwrap();
    assert_eq!(
        engine.revoke_application(Capability::AppHandle),
        Ok(ControlEffect::ApplicationChanged)
    );
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert_eq!(
        engine
            .host
            .validate_call("dev.test.application", &app_ticket, Capability::AppHandle)
            .err(),
        Some(ekdys_core::HostError::StaleTicket)
    );
    assert_eq!(engine.control("start app"), Err("permission_denied"));
    engine.approve_application(Capability::AppHandle).unwrap();
    engine.control("start app").unwrap();
    send(&mut engine, 3, "new explicit application decision recovers").unwrap();
    assert!(drain(&mut engine).into_iter().all(|result| result.is_ok()));
}

#[test]
fn locked_startup_cannot_execute_or_grant_and_unlock_requires_new_decisions() {
    let app = application();
    let extension = extension();
    let policy = crate::test_support::authorization_policy(&app, Some(&extension));
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let evaluate = evaluator();
    let mut engine = Engine::new(
        app,
        Some(extension),
        Duration::from_secs(900),
        Arc::new(move |source, input, cancellation, report| {
            observed.fetch_add(1, Ordering::SeqCst);
            evaluate(source, input, cancellation, report)
        }),
        crate::test_support::subject_ids(),
        policy,
        StartupAuthorization::Locked,
    )
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(engine.revision(), 0);
    assert_eq!(engine.view().err(), Some("authorization_locked"));
    assert_eq!(
        engine.approve_application(Capability::AppHandle),
        Err("authorization_locked")
    );
    assert_eq!(
        engine.approve_extension(Capability::EventRead),
        Err("authorization_locked")
    );
    assert_eq!(engine.control("start app"), Err("authorization_locked"));
    engine.control("unlock authorization").unwrap();
    assert_eq!(engine.control("start app"), Err("permission_denied"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    engine.approve_application(Capability::AppHandle).unwrap();
    engine.control("start app").unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    send(&mut engine, 1, "new consent after persistent unlock").unwrap();
    let ticket = engine
        .host
        .begin_call("dev.test.application", Capability::AppHandle)
        .unwrap();
    engine.control("lock authorization").unwrap();
    assert_eq!(
        engine
            .host
            .finish_call("dev.test.application", ticket, Capability::AppHandle)
            .err(),
        Some(ekdys_core::HostError::AuthorizationLocked)
    );
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

fn policy(
    app: &Package,
    app_allowed: &[Capability],
    extension: Option<(&Package, &[Capability])>,
) -> AuthorizationPolicy {
    let entry = |package: &Package, capabilities: &[Capability]| {
        json!({
            "id":package.manifest().name,
            "packageHash":crate::encoding::encode_hex(package.sha256()),
            "capabilities":capabilities,
        })
    };
    let mut entries = vec![entry(app, app_allowed)];
    if let Some((package, allowed)) = extension {
        entries.push(entry(package, allowed));
    }
    AuthorizationPolicy::from_value(json!(entries)).unwrap()
}

#[test]
fn blocked_startup_never_evaluates_and_new_policy_requires_a_new_explicit_host() {
    let mut original = engine(false);
    send(&mut original, 1, "normal original instance").unwrap();
    let original_ticket = original
        .host
        .begin_call("dev.test.application", Capability::AppHandle)
        .unwrap();
    let observed = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&observed);
    let mut blocked = Engine::new(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        Arc::new(move |_, _, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("test_unexpected_evaluation".into())
        }),
        crate::test_support::subject_ids(),
        AuthorizationPolicy::from_value(json!([])).unwrap(),
        StartupAuthorization::Approved,
    )
    .unwrap();
    assert_eq!(observed.load(Ordering::SeqCst), 0);
    assert_eq!((blocked.revision(), blocked.input_revision()), (0, 0));
    assert!(blocked.state.is_null());
    assert_eq!(blocked.view().err(), Some("policy_denied"));
    assert_management_status(
        &blocked,
        "disabled",
        Some("policy_denied"),
        Some(("disabled", Some("policy_denied"))),
    );
    for command in ["start app", "start extension"] {
        assert_eq!(blocked.control(command), Err("policy_denied"));
    }
    assert_eq!(
        blocked.approve_application(Capability::AppHandle),
        Err("policy_denied")
    );
    assert_eq!(
        blocked.approve_extension(Capability::EventRead),
        Err("policy_denied")
    );
    let expanded =
        crate::test_support::authorization_policy(&blocked.app, blocked.extension.as_deref());
    assert_eq!(
        blocked.apply_authorization(expanded),
        Err("authorization_update_not_restrictive")
    );
    assert_eq!(observed.load(Ordering::SeqCst), 0);
    assert_eq!(
        blocked.host.validate_call(
            "dev.test.application",
            &original_ticket,
            Capability::AppHandle
        ),
        Err(ekdys_core::HostError::StaleTicket)
    );

    // The trusted test assembly explicitly provides fresh per-capability consent;
    // production obtains it from the original authenticated prompt flow.
    let mut recovered = engine(false);
    assert_eq!(recovered.metrics().accepted, 0);
    send(&mut recovered, 1, "fresh approved operation").unwrap();
    assert_eq!(recovered.metrics().accepted, 1);
    assert_eq!(original.metrics().accepted, 1);
    assert_eq!(
        recovered.host.validate_call(
            "dev.test.application",
            &original_ticket,
            Capability::AppHandle
        ),
        Err(ekdys_core::HostError::StaleTicket)
    );
}

#[test]
fn policy_binding_is_preflighted_then_extension_revocation_retains_owner_and_preserves_application()
{
    let started = Arc::new(AtomicBool::new(false));
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        gated_evaluator(
            Arc::clone(&started),
            Arc::new(AtomicBool::new(false)),
            "view",
        ),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "inflight before deployment revocation").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !started.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "extension did not start");
        thread::yield_now();
    }
    send(&mut engine, 2, "queued before deployment revocation").unwrap();
    assert_eq!(engine.queue.len(), 1);
    let owner = engine.inflight.as_ref().unwrap().thread.thread().id();
    let state = engine.state.clone();
    let view = engine.view().unwrap().clone();
    let revision = engine.revision();
    let floor = engine.highest_request.clone();
    let app_ticket = engine
        .host
        .begin_call("dev.test.application", Capability::AppHandle)
        .unwrap();
    let extension_ticket = engine
        .host
        .begin_call("dev.test.extension", Capability::EventRead)
        .unwrap();

    // A candidate that would also block the application cannot partially apply
    // when its extension artifact fails binding.
    let replacement = package("dev.test.extension", "different bytes", true);
    let invalid = policy(&engine.app, &[], Some((&replacement, &EXTENSION_CAPS)));
    assert_eq!(
        engine.apply_authorization(invalid),
        Err("authorization_package_mismatch")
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
    engine
        .host
        .validate_call("dev.test.application", &app_ticket, Capability::AppHandle)
        .unwrap();

    let restricted = policy(
        &engine.app,
        &[Capability::AppHandle],
        Some((
            engine.extension.as_deref().unwrap(),
            &[Capability::EventSubscribe, Capability::AppInvoke],
        )),
    );
    assert_eq!(
        engine.apply_authorization(restricted),
        Ok(ControlEffect::Unchanged)
    );
    assert!(engine.queue.is_empty());
    assert_eq!(
        engine.inflight.as_ref().unwrap().thread.thread().id(),
        owner
    );
    assert!(
        engine
            .inflight
            .as_ref()
            .unwrap()
            .cancellation
            .is_cancelled()
    );
    assert_eq!(engine.state, state);
    assert_eq!(engine.view().unwrap(), &view);
    assert_eq!(engine.revision(), revision);
    assert_eq!(engine.highest_request, floor);
    engine
        .host
        .validate_call("dev.test.application", &app_ticket, Capability::AppHandle)
        .unwrap();
    assert_eq!(
        engine.host.validate_call(
            "dev.test.extension",
            &extension_ticket,
            Capability::EventRead
        ),
        Err(ekdys_core::HostError::StaleTicket)
    );
    assert_eq!(
        engine.approve_extension(Capability::EventRead),
        Err("policy_denied")
    );
    assert_eq!(engine.control("start extension"), Err("policy_denied"));
    let previous =
        crate::test_support::authorization_policy(&engine.app, engine.extension.as_deref());
    assert_eq!(
        engine.apply_authorization(previous),
        Err("authorization_update_not_restrictive")
    );
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("stale_ticket")
    );
    assert!(engine.inflight.is_none());
    assert_eq!(engine.revision(), revision);
    send(&mut engine, 3, "application continues independently").unwrap();
    assert!(engine.inflight.is_none());
    assert_eq!(engine.metrics().accepted, 3);
    assert_eq!(engine.metrics().extension_committed, 0);
    // Both the invalid queued delivery and the joined old owner are observed.
    assert_eq!(engine.metrics().extension_failed, 2);
}

#[test]
fn unchanged_policy_preserves_runtime_revocation_and_application_limit_clears_only_owned_business_state()
 {
    let mut engine = engine(true);
    send(&mut engine, 1, "normal operation").unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    engine.control("revoke read").unwrap();
    let unchanged =
        crate::test_support::authorization_policy(&engine.app, engine.extension.as_deref());
    assert_eq!(
        engine.apply_authorization(unchanged),
        Ok(ControlEffect::Unchanged)
    );
    assert_eq!(engine.control("start extension"), Err("permission_denied"));
    engine.approve_extension(Capability::EventRead).unwrap();
    engine.control("start extension").unwrap();
    send(&mut engine, 2, "new explicit approval").unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    let revision = engine.revision();
    let input_revision = engine.input_revision();
    let floor = engine.highest_request.clone();
    let accepted = engine.metrics().accepted;
    let restricted = policy(
        &engine.app,
        &[],
        Some((engine.extension.as_deref().unwrap(), &EXTENSION_CAPS)),
    );
    assert_eq!(
        engine.apply_authorization(restricted),
        Ok(ControlEffect::ApplicationChanged)
    );
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert_eq!(engine.view().err(), Some("policy_denied"));
    assert_eq!(
        (engine.revision(), engine.input_revision()),
        (revision, input_revision)
    );
    assert_eq!(engine.highest_request, floor);
    assert_eq!(engine.metrics().accepted, accepted);
    assert_eq!(
        engine.approve_application(Capability::AppHandle),
        Err("policy_denied")
    );
    assert_eq!(engine.control("start app"), Err("policy_denied"));
    let repeated = policy(
        &engine.app,
        &[],
        Some((engine.extension.as_deref().unwrap(), &EXTENSION_CAPS)),
    );
    let generation = engine
        .host
        .status("dev.test.application")
        .unwrap()
        .generation;
    assert_eq!(
        engine.apply_authorization(repeated),
        Ok(ControlEffect::Unchanged)
    );
    assert_eq!(
        engine
            .host
            .status("dev.test.application")
            .unwrap()
            .generation,
        generation
    );
    engine.control("lock authorization").unwrap();
    engine.control("unlock authorization").unwrap();
    assert_eq!(
        engine.approve_application(Capability::AppHandle),
        Err("policy_denied")
    );
    assert_eq!(engine.control("start app"), Err("policy_denied"));
}

#[test]
fn optional_policy_denial_keeps_required_permissions_and_blocks_only_unauthorized_delivery() {
    let app = application();
    let original = extension();
    let mut manifest = serde_json::to_value(original.manifest()).unwrap();
    for permission in manifest["permissions"].as_array_mut().unwrap() {
        if permission["capability"] == Capability::EventRead.as_str() {
            permission["required"] = json!(false);
        }
    }
    let optional = admitted_package(&manifest.to_string(), original.source());
    let ceiling = policy(
        &app,
        &[Capability::AppHandle],
        Some((
            &optional,
            &[Capability::EventSubscribe, Capability::AppInvoke],
        )),
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let base = evaluator();
    let mut engine = Engine::new(
        app,
        Some(optional),
        Duration::from_secs(900),
        Arc::new(move |source, input, cancellation, report| {
            if source.source == "extension" {
                observed.fetch_add(1, Ordering::SeqCst);
            }
            base(source, input, cancellation, report)
        }),
        crate::test_support::subject_ids(),
        ceiling,
        StartupAuthorization::Approved,
    )
    .unwrap();
    assert_management_status(
        &engine,
        "enabled",
        None,
        Some(("enabled", Some("policy_denied"))),
    );
    for capability in [Capability::EventSubscribe, Capability::AppInvoke] {
        let ticket = engine
            .host
            .begin_call("dev.test.extension", capability)
            .unwrap();
        engine
            .host
            .finish_call("dev.test.extension", ticket, capability)
            .unwrap();
    }
    assert_eq!(
        engine
            .host
            .check_call("dev.test.extension", Capability::EventRead),
        Err(ekdys_core::HostError::PolicyDenied)
    );
    assert_eq!(
        engine.approve_extension(Capability::EventRead),
        Err("policy_denied")
    );
    send(&mut engine, 1, "required application operation continues").unwrap();
    assert!(engine.inflight.is_none());
    assert!(engine.queue.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(engine.metrics().accepted, 1);
    assert_eq!(engine.view().unwrap()["text"], "1");
}
