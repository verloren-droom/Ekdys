use super::*;
use crate::test_support::package as admitted_package;
use ekdys_core::PluginState;
use ekdys_package::{Package, package_sha256};
use std::thread;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::Instant,
};

#[path = "engine-tests/authorization.rs"]
mod authorization;
#[path = "engine-tests/contributions.rs"]
mod contributions;
#[path = "engine-tests/dependencies.rs"]
mod dependencies;
#[path = "engine-tests/execution_failure.rs"]
mod execution_failure;
#[path = "engine-tests/extension_lifetime.rs"]
mod extension_lifetime;
#[cfg(all(feature = "media", unix))]
#[path = "engine-tests/media.rs"]
mod media;
#[cfg(unix)]
#[path = "engine-tests/peers.rs"]
mod peers;
#[path = "engine-tests/request_lifecycle.rs"]
mod request_lifecycle;
#[cfg(all(feature = "sqlcipher", unix))]
#[path = "engine-tests/storage.rs"]
mod storage;
#[path = "engine-tests/subjects.rs"]
mod subjects;
#[path = "engine-tests/temporary.rs"]
mod temporary;

#[cfg(not(all(feature = "sqlcipher", unix)))]
#[test]
fn publication_without_the_backend_refuses_and_shares_the_spent_request_floor() {
    let mut engine = engine(false);
    for request in [
        json!({"version":1,"kind":"event","id":1,"operation":"publish","key":"1234567890abcdef1234567890abcdef","revision":1,"inputRevision":1,"action":"append","value":"synthetic publication"}),
        json!({"version":1,"kind":"event","id":2,"operation":"lookup","key":"1234567890abcdef1234567890abcdef"}),
    ] {
        let DispatchResult::Publication(result) =
            engine.dispatch("subject:1", &request.to_string()).unwrap()
        else {
            panic!("backend refusal entered another domain")
        };
        assert_eq!(
            serde_json::to_value(result).unwrap()["code"],
            "storage_unsupported"
        );
    }
    assert_eq!(engine.request_floor("subject:1"), Ok(2));
    assert_eq!(
        send(&mut engine, 2, "spent number").err(),
        Some("request_repeated")
    );
    assert_eq!(
        send(&mut engine, 3, "normal event remains usable")
            .unwrap()
            .revision,
        2
    );
}

fn validate_view(value: &Value) -> Result<(), &'static str> {
    validate_and_normalize_view(&mut value.clone())
}

fn package(id: &str, source: &str, extension: bool) -> Package {
    let permissions = if extension {
        EXTENSION_CAPS.iter().map(|capability| json!({"capability":capability.as_str(),"scope":"app:dev.test.application/main","purpose":"synthetic test","required":true})).collect::<Vec<_>>()
    } else {
        vec![
            json!({"capability":"host.app.handle","scope":"self","purpose":"synthetic test","required":true}),
        ]
    };
    let mut manifest = json!({"formatVersion":1,"name":id,"version":"0.1.1","apiVersion":1,"target":"server","main":"plugin.js","permissions":permissions});
    if extension {
        manifest["contributions"] = json!([
            {"type":"event.subscription","id":"on-changed","topic":"changed"}
        ]);
    }
    admitted_package(&manifest.to_string(), source)
}

fn application() -> Package {
    package("dev.test.application", "application", false)
}
fn extension() -> Package {
    package("dev.test.extension", "extension", true)
}

fn declaration() -> Value {
    json!({"inputBinding":"view","text":"Synthetic state","input":{"id":"append","label":"Append","maxBytes":512},"items":[]})
}

fn application_output(input: &str) -> String {
    let input = parse_json(input).unwrap();
    if input["event"]["value"] == "invalid-output" {
        return "{}".into();
    }
    let count = if input["event"].is_null() {
        0
    } else {
        input["state"]["count"].as_u64().unwrap() + 1
    };
    let mut view = declaration();
    view["text"] = json!(count.to_string());
    let events = if input["event"].is_null() {
        vec![]
    } else {
        vec![json!({"topic":"changed","payload":{"count":count}})]
    };
    json!({"eventVersion":1,"state":{"count":count},"view":view,"events":events}).to_string()
}

fn evaluator() -> Arc<Evaluation> {
    Arc::new(|source, input, _, _| {
        Ok(if source.source == "application" {
            application_output(input)
        } else {
            json!({"eventVersion":1,"invocation":{"action":"append","value":"synthetic response"}})
                .to_string()
        })
    })
}

fn engine(extension_enabled: bool) -> Engine {
    crate::test_support::engine(
        application(),
        extension_enabled.then(extension),
        Duration::from_secs(900),
        evaluator(),
        crate::test_support::subject_ids(),
    )
    .unwrap()
}

#[test]
fn positional_requests_do_not_enter_evaluation_or_spend_ids() {
    let mut engine = engine(false);
    let before = (
        engine.state.clone(),
        engine.revision(),
        engine.input_revision(),
    );
    for kind in ["data", "input"] {
        let raw = json!([2, kind, 1, 1, 1, "append", "synthetic positional request"]).to_string();
        let parsed = ParsedRequest::parse(&raw);
        assert!(
            matches!(parsed.into_value(), Err("invalid_input")),
            "{kind}"
        );
        assert_eq!(
            engine.dispatch("subject:1", &raw).err(),
            Some("invalid_input")
        );
        assert_eq!(engine.request_floor("subject:1"), Ok(0));
        assert_eq!(
            (
                engine.state.clone(),
                engine.revision(),
                engine.input_revision()
            ),
            before
        );
    }
    assert_eq!(
        send(&mut engine, 1, "valid after malformed requests")
            .unwrap()
            .revision,
        2
    );
}

#[test]
fn positional_extension_invocation_cannot_commit_and_next_delivery_recovers() {
    let calls = AtomicUsize::new(0);
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, _, _| {
        if source.source == "application" {
            return Ok(application_output(input));
        }
        let invocation = if calls.fetch_add(1, Ordering::Relaxed) == 0 {
            json!(["append", "synthetic invalid invocation"])
        } else {
            json!({"action":"append","value":"synthetic valid invocation"})
        };
        Ok(json!({"eventVersion":1,"invocation":invocation}).to_string())
    });
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "first application commit").unwrap();
    let revision = engine.revision();
    let results = drain(&mut engine);
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].as_ref().err().copied(),
        Some("invalid_extension_output")
    );
    assert_eq!(engine.revision(), revision);
    assert_eq!(engine.state, json!({"count":1}));
    assert!(engine.inflight.is_none() && engine.queue.is_empty());
    send(&mut engine, 2, "next application commit").unwrap();
    let results = drain(&mut engine);
    assert_eq!(results.len(), 1);
    assert!(results[0].is_ok());
    assert_eq!(engine.state, json!({"count":3}));
    assert_eq!(engine.metrics().extension_failed, 1);
    assert_eq!(engine.metrics().extension_committed, 1);
    engine.shutdown_extension().unwrap();
}

#[test]
fn positional_plugin_outputs_cannot_commit_and_new_requests_recover() {
    let evaluate: Arc<Evaluation> = Arc::new(|_, input, _, _| {
        let event = parse_json(input).unwrap();
        let mut output = parse_json(&application_output(input)).unwrap();
        match event["event"]["value"].as_str() {
            Some("positional-output") => {
                output = json!([1, output["state"], output["view"], output["events"]]);
            }
            Some("positional-emission") => {
                output["events"][0] = json!(["changed", {"count":1}]);
            }
            Some("valid-array-payload") => output["events"][0]["payload"] = json!([1, 2]),
            _ => {}
        }
        Ok(output.to_string())
    });
    let mut engine = crate::test_support::engine(
        application(),
        None,
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let before = (
        engine.state.clone(),
        engine.revision(),
        engine.input_revision(),
    );
    for (id, value) in [(1, "positional-output"), (2, "positional-emission")] {
        assert_eq!(
            send(&mut engine, id, value).err(),
            Some("invalid_application_output")
        );
        assert_eq!(engine.request_floor("subject:1"), Ok(id));
        assert_eq!(
            (
                engine.state.clone(),
                engine.revision(),
                engine.input_revision()
            ),
            before
        );
        assert!(engine.queue.is_empty());
    }
    assert_eq!(
        send(&mut engine, 3, "valid-array-payload")
            .unwrap()
            .revision,
        2
    );
}

#[cfg(not(all(feature = "sqlcipher", unix)))]
#[test]
fn public_data_without_the_backend_refuses_without_an_in_memory_write_then_events_continue() {
    let mut engine = engine(false);
    let before = (
        engine.state.clone(),
        engine.revision(),
        engine.input_revision(),
    );
    let mut request = parse_json(&input(1, 1, "synthetic data operation")).unwrap();
    request["kind"] = json!("data");
    let DispatchResult::Data(result) = engine.dispatch("subject:1", &request.to_string()).unwrap()
    else {
        panic!("data request fell back to an event");
    };
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        json!({"version":1,"kind":"data_result","id":1,"status":"rejected","code":"storage_unsupported"})
    );
    assert_eq!(
        (
            engine.state.clone(),
            engine.revision(),
            engine.input_revision()
        ),
        before
    );
    assert_eq!(engine.request_floor("subject:1"), Ok(1));
    assert_eq!(engine.metrics.accepted, 0);
    assert_eq!(engine.metrics.rejected, 1);
    let commit = send(
        &mut engine,
        2,
        "ordinary operation after explicit data refusal",
    )
    .unwrap();
    assert_eq!(commit.revision, 2);
    assert_eq!(engine.state["count"], 1);
}

fn assert_management_status(
    engine: &Engine,
    application_state: &str,
    application_error: Option<&str>,
    extension: Option<(&str, Option<&str>)>,
) {
    let authorization_locked = engine.host.authorization_locked();
    let business = (
        engine.state.clone(),
        engine.view.clone(),
        engine.revision(),
        engine.input_revision(),
        engine.highest_request.clone(),
        serde_json::to_value(engine.metrics()).unwrap(),
    );
    let lifecycle = || {
        json!({"application":engine.host.status(&engine.app.manifest().name).unwrap(),
        "extension":engine.extension.as_ref().map(|package| {
            engine.host.status(&package.manifest().name).unwrap()
        })})
    };
    let observe_delivery = |delivery: &Delivery| {
        (
            delivery.event.clone(),
            delivery.revision,
            delivery.input_revision,
            engine.host.validate_call(
                &engine.app.manifest().name,
                &delivery.app_ticket,
                Capability::AppHandle,
            ),
            engine.check_delivery(&delivery.tickets),
        )
    };
    let owner = || {
        engine.inflight.as_ref().map(|flight| {
            (
                flight.thread.thread().id(),
                flight.cancellation.is_cancelled(),
                observe_delivery(&flight.delivery),
            )
        })
    };
    let generations = lifecycle();
    let queued: Vec<_> = engine.queue.iter().map(&observe_delivery).collect();
    let inflight = owner();
    assert_eq!(
        serde_json::to_value(engine.status().unwrap()).unwrap(),
        json!({"authorization_locked":authorization_locked,
        "execution":business.5["application_execution"],"rejected":business.5["rejected"],
        "application":{"id":"dev.test.application","state":application_state,
        "call_error":application_error},"extension":extension.map(|(state, error)| {
            json!({"id":"dev.test.extension","state":state,"call_error":error})
        })})
    );
    assert_eq!(
        (
            engine.state.clone(),
            engine.view.clone(),
            engine.revision(),
            engine.input_revision(),
            engine.highest_request.clone(),
            serde_json::to_value(engine.metrics()).unwrap(),
        ),
        business
    );
    assert_eq!(engine.host.authorization_locked(), authorization_locked);
    assert_eq!(lifecycle(), generations);
    assert_eq!(
        engine
            .queue
            .iter()
            .map(&observe_delivery)
            .collect::<Vec<_>>(),
        queued
    );
    assert_eq!(owner(), inflight);
}

#[test]
fn management_status_tracks_expiry_dependencies_and_explicit_recovery_without_mutation() {
    let mut engine = engine(true);
    send(&mut engine, 1, "normal first subject event").unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    let peer = input(1, engine.revision(), "normal second subject event");
    engine.dispatch("subject:2", &peer).unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    assert_eq!(engine.highest_request.as_ref(), [1, 1]);
    assert_management_status(&engine, "enabled", None, Some(("enabled", None)));
    assert_eq!(engine.control("status"), Err("unknown_control"));

    // Establish business first, then observe a real permission expiry. Other
    // required permissions remain valid; the status is an overall call check.
    engine
        .host
        .decide(
            "dev.test.extension",
            Capability::EventRead,
            Consent::Allow,
            Duration::from_millis(1),
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while engine
        .host
        .check_call("dev.test.extension", Capability::EventRead)
        .is_ok()
    {
        assert!(Instant::now() < deadline, "extension grant did not expire");
        thread::yield_now();
    }
    assert_management_status(
        &engine,
        "enabled",
        None,
        Some(("enabled", Some("permission_denied"))),
    );
    engine
        .approve_extension(Capability::EventSubscribe)
        .unwrap();
    assert_management_status(
        &engine,
        "enabled",
        None,
        Some(("enabled", Some("permission_denied"))),
    );
    assert_eq!(
        engine.control("stop app"),
        Ok(ControlEffect::ApplicationChanged)
    );
    assert_management_status(
        &engine,
        "disabled",
        Some("plugin_disabled"),
        Some(("enabled", Some("permission_denied"))),
    );
    engine.approve_extension(Capability::EventRead).unwrap();
    assert_management_status(
        &engine,
        "disabled",
        Some("plugin_disabled"),
        Some(("enabled", Some("plugin_disabled"))),
    );
    assert_eq!(
        engine.control("start app"),
        Ok(ControlEffect::ApplicationChanged)
    );
    assert_management_status(&engine, "enabled", None, Some(("enabled", None)));

    engine
        .host
        .decide(
            "dev.test.application",
            Capability::AppHandle,
            Consent::Allow,
            Duration::from_millis(1),
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while engine.view().is_ok() {
        assert!(
            Instant::now() < deadline,
            "application grant did not expire"
        );
        thread::yield_now();
    }
    assert_management_status(
        &engine,
        "enabled",
        Some("permission_denied"),
        Some(("enabled", Some("permission_denied"))),
    );
    engine.approve_application(Capability::AppHandle).unwrap();
    assert_management_status(&engine, "enabled", None, Some(("enabled", None)));
    assert_eq!(engine.control("revoke read"), Ok(ControlEffect::Unchanged));
    assert_management_status(
        &engine,
        "enabled",
        None,
        Some(("disabled", Some("plugin_disabled"))),
    );
    engine.approve_extension(Capability::EventRead).unwrap();
    assert_management_status(
        &engine,
        "enabled",
        None,
        Some(("disabled", Some("plugin_disabled"))),
    );
    assert_eq!(
        engine.control("start extension"),
        Ok(ControlEffect::Unchanged)
    );
    assert_management_status(&engine, "enabled", None, Some(("enabled", None)));
    send(
        &mut engine,
        2,
        "new event after current status was observed",
    )
    .unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    assert_eq!(engine.state["count"], 2);
    assert_eq!(engine.highest_request.as_ref(), [2, 1]);

    let mut application_only = self::engine(false);
    send(&mut application_only, 1, "normal event without extension").unwrap();
    assert_management_status(&application_only, "enabled", None, None);
    application_only.control("stop app").unwrap();
    assert_management_status(&application_only, "disabled", Some("plugin_disabled"), None);
}

#[test]
fn management_status_rejects_missing_host_entries_without_hiding_installed_packages() {
    for id in ["dev.test.application", "dev.test.extension"] {
        let mut engine = engine(true);
        send(&mut engine, 1, "normal work before host entry removal").unwrap();
        assert!(drain(&mut engine)[0].is_ok());
        engine.host.uninstall(id).unwrap();
        let state = engine.state.clone();
        let view = engine.view.clone();
        let revision = engine.revision();
        let execution = serde_json::to_value(engine.metrics()).unwrap();
        assert_eq!(engine.status().err(), Some("plugin_missing"));
        assert_eq!(engine.state, state);
        assert_eq!(engine.view, view);
        assert_eq!(engine.revision(), revision);
        assert_eq!(engine.highest_request.as_ref(), [1, 0]);
        assert_eq!(serde_json::to_value(engine.metrics()).unwrap(), execution);
    }
}

#[test]
fn exact_artifact_admission_precedes_execution_and_preserves_capability_control() {
    let original = application();
    let manifest = serde_json::to_string(original.manifest()).unwrap();
    let source = original.source().to_owned();
    let digest = package_sha256(&manifest, &source).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let evaluations = calls.clone();
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, _, _| {
        assert!(matches!(
            source.source,
            "application" | "reviewed replacement"
        ));
        evaluations.fetch_add(1, Ordering::Relaxed);
        Ok(application_output(input))
    });
    let start = |expected: &str, manifest: &str, source: &str| {
        let package = Package::from_parts(manifest, source.to_owned())?;
        package.require_sha256(expected)?;
        crate::test_support::engine(
            package,
            None,
            Duration::from_secs(60),
            evaluate.clone(),
            crate::test_support::subject_ids(),
        )
    };

    let mut changed_manifest = serde_json::from_str::<Value>(&manifest).unwrap();
    changed_manifest["permissions"][0]["purpose"] = json!("unreviewed purpose");
    let changed_manifest = changed_manifest.to_string();
    for (candidate_manifest, candidate_source) in [
        (manifest.as_str(), "unreviewed replacement"),
        (changed_manifest.as_str(), source.as_str()),
    ] {
        assert_eq!(
            start(&digest, candidate_manifest, candidate_source)
                .err()
                .map(ServerError::code),
            Some("package_reference_mismatch")
        );
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    let snapshot = Package::from_parts(&manifest, source.clone()).unwrap();
    let mut host = Host::new().unwrap();
    host.install(snapshot.manifest().clone()).unwrap();
    assert_eq!(
        host.begin_call(&snapshot.manifest().name, Capability::AppHandle)
            .err(),
        Some(ekdys_core::HostError::Disabled)
    );
    assert_eq!(
        host.enable(&snapshot.manifest().name),
        Err(ekdys_core::HostError::PermissionDenied)
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    let mut engine = crate::test_support::engine(
        snapshot,
        None,
        Duration::from_secs(60),
        evaluate.clone(),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    send(&mut engine, 1, "allowed original").unwrap();
    engine.control("stop app").unwrap();
    let stopped = calls.load(Ordering::Relaxed);
    assert_eq!(
        send(&mut engine, 2, "stopped").err(),
        Some("plugin_disabled")
    );
    assert_eq!(calls.load(Ordering::Relaxed), stopped);
    engine.control("start app").unwrap();
    send(&mut engine, 3, "allowed after restart").unwrap();

    assert_eq!(
        start(&digest, &manifest, "reviewed replacement")
            .err()
            .map(ServerError::code),
        Some("package_reference_mismatch")
    );
    let replacement_digest = package_sha256(&manifest, "reviewed replacement").unwrap();
    let mut replacement = start(&replacement_digest, &manifest, "reviewed replacement").unwrap();
    send(&mut replacement, 1, "explicitly reviewed update").unwrap();
    send(&mut engine, 4, "original snapshot remains independent").unwrap();
}

fn input(id: u64, revision: u64, value: &str) -> String {
    json!({"version":1,"kind":"input","id":id,"revision":revision,"inputRevision":1,"action":"append","value":value})
        .to_string()
}

fn send(engine: &mut Engine, id: u64, value: &str) -> Result<Commit, &'static str> {
    let mut value = parse_json(&input(id, engine.revision(), value)).unwrap();
    value["inputRevision"] = json!(engine.input_revision());
    match engine.dispatch("subject:1", &value.to_string())? {
        DispatchResult::Event(commit) => Ok(commit),
        DispatchResult::Data(_) | DispatchResult::Publication(_) | DispatchResult::Upload(_) => {
            panic!("expected an application event result")
        }
    }
}

fn drain(engine: &mut Engine) -> Vec<Result<Commit, &'static str>> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut results = vec![];
    while engine.inflight.is_some() || !engine.queue.is_empty() {
        if let Some(result) = engine.poll_extension() {
            results.push(result);
        }
        assert!(Instant::now() < deadline, "extension did not terminate");
        thread::yield_now();
    }
    results
}

#[test]
fn execution_samples_distinguish_subjects_rejections_and_recovery_without_business_content() {
    // Synthetic durations make retention deterministic; real transport timing
    // and stage boundaries are exercised by the executor's process journeys.
    let evaluate: Arc<Evaluation> = Arc::new(|_, raw, _, report| {
        let event = parse_json(raw).unwrap()["event"].clone();
        report.elapsed_us = Some(if event.is_null() {
            10
        } else {
            match event["value"].as_str().unwrap() {
                "invalid-output" => 120,
                "worker-failure" => 110,
                "first subject" | "second subject" => 100,
                _ => 50,
            }
        });
        if event["value"] == "worker-failure" {
            return Err("script_execution".into());
        }
        Ok(application_output(raw))
    });
    let mut engine = crate::test_support::engine(
        application(),
        None,
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let initial = serde_json::to_value(engine.executions()).unwrap();
    assert_eq!(initial["observed"], 1);
    assert_eq!(initial["samples"][0]["kind"], "initialization");
    assert!(initial["samples"][0]["subject"].is_null());
    assert!(initial["samples"][0]["request_id"].is_null());
    assert!(initial["samples"][1].is_null());

    send(&mut engine, 1, "first subject").unwrap();
    let peer = input(1, engine.revision(), "second subject");
    engine.dispatch("subject:2", &peer).unwrap();
    let paired = serde_json::to_value(engine.executions()).unwrap();
    assert_eq!(paired["observed"], 3);
    for (position, subject) in [(0, "subject:1"), (1, "subject:2")] {
        assert_eq!(paired["samples"][position]["kind"], "client");
        assert_eq!(paired["samples"][position]["subject"], subject);
        assert_eq!(paired["samples"][position]["request_id"], 1);
        assert!(paired["samples"][position]["error"].is_null());
    }
    let committed = (engine.state.clone(), engine.view.clone(), engine.revision());
    assert_eq!(
        send(&mut engine, 2, "invalid-output").err(),
        Some("invalid_application_output")
    );
    assert_eq!(
        (engine.state.clone(), engine.view.clone(), engine.revision()),
        committed
    );
    let invalid = serde_json::to_value(engine.executions()).unwrap();
    assert_eq!(invalid["observed"], 4);
    assert_eq!(invalid["samples"][0]["request_id"], 2);
    assert!(
        invalid["samples"][0]["error"].is_null(),
        "execution success must not be described as a business commit"
    );
    assert_eq!(
        engine.metrics().application_last_error,
        Some("invalid_application_output".into())
    );
    assert_eq!(
        send(&mut engine, 3, "worker-failure").err(),
        Some("script_execution")
    );
    assert_eq!(
        (engine.state.clone(), engine.view.clone(), engine.revision()),
        committed
    );
    send(&mut engine, 4, "corrected fresh operation").unwrap();
    let retained = serde_json::to_value(engine.executions()).unwrap();
    assert_eq!(retained["observed"], 6);
    assert_eq!(retained["samples"].as_array().unwrap().len(), 3);
    assert_eq!(retained["samples"][0]["request_id"], 2);
    assert_eq!(retained["samples"][1]["request_id"], 3);
    assert_eq!(retained["samples"][1]["error"], "script_execution");
    assert_eq!(retained["samples"][2]["subject"], "subject:1");
    assert_eq!(retained["samples"][2]["request_id"], 1);
    assert_eq!(engine.state["count"], 3);

    engine
        .host
        .decide(
            "dev.test.application",
            Capability::AppHandle,
            Consent::Deny,
            Duration::from_secs(900),
        )
        .unwrap();
    assert_eq!(
        send(&mut engine, 5, "not evaluated").err(),
        Some("plugin_disabled")
    );
    assert_eq!(serde_json::to_value(engine.executions()).unwrap(), retained);
    engine.approve_application(Capability::AppHandle).unwrap();
    engine.host.enable("dev.test.application").unwrap();
    send(&mut engine, 6, "new authorized operation").unwrap();
    let before_read = (
        engine.state.clone(),
        engine.view.clone(),
        engine.revision(),
        engine.highest_request.clone(),
        serde_json::to_value(engine.metrics()).unwrap(),
    );
    let final_samples = serde_json::to_value(engine.executions()).unwrap();
    assert_eq!(final_samples["observed"], 7);
    assert_eq!(final_samples["samples"], retained["samples"]);
    assert_eq!(
        (
            engine.state.clone(),
            engine.view.clone(),
            engine.revision(),
            engine.highest_request.clone(),
            serde_json::to_value(engine.metrics()).unwrap(),
        ),
        before_read
    );
    let encoded = serde_json::to_string(engine.executions()).unwrap();
    for content in [
        "first subject",
        "second subject",
        "invalid-output",
        "application",
        "Append",
    ] {
        assert!(
            !encoded.contains(content),
            "business content entered execution observations"
        );
    }

    // A trusted evaluator without measurements does not invent a 0us sample.
    let mut unobserved = self::engine(false);
    send(&mut unobserved, 1, "normal unmeasured operation").unwrap();
    assert_eq!(
        serde_json::to_value(unobserved.executions()).unwrap(),
        json!({"observed":0,"samples":[null,null,null]})
    );
}

#[test]
fn extension_execution_samples_are_consumed_once_by_poll_and_shutdown_without_late_commits() {
    let (entered, started) = mpsc::sync_channel(1);
    let evaluate: Arc<Evaluation> = Arc::new(move |source, raw, cancellation, report| {
        let event = parse_json(raw).unwrap()["event"].clone();
        if source.source == "application" {
            report.elapsed_us = Some(if event["kind"] == "invoke" { 300 } else { 10 });
            let mut output = parse_json(&application_output(raw)).unwrap();
            output["view"]["inputBinding"] = json!("declaration");
            if !event.is_null() {
                output["events"][0]["payload"]["mode"] = event["value"].clone();
            }
            return Ok(output.to_string());
        }
        let mode = event["payload"]["mode"].as_str().unwrap();
        entered.send(()).map_err(|_| "test_observer_closed")?;
        if mode != "fresh" {
            let until = Instant::now() + Duration::from_secs(2);
            while !cancellation.is_cancelled() {
                if Instant::now() >= until {
                    return Err("test_gate_timeout".into());
                }
                thread::yield_now();
            }
        }
        report.elapsed_us = Some(match mode {
            "late" => 100,
            "cancelled" => 200,
            _ => 50,
        });
        match mode {
            "late" => Ok(
                json!({"eventVersion":1,"invocation":{"action":"append","value":"late result"}})
                    .to_string(),
            ),
            "cancelled" => Err("worker_cancelled".into()),
            _ => Ok(
                json!({"eventVersion":1,"invocation":{"action":"append","value":"fresh reply"}})
                    .to_string(),
            ),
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
    send(&mut engine, 1, "late").unwrap();
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        serde_json::to_value(engine.executions()).unwrap()["observed"],
        2
    );
    let committed = (engine.state.clone(), engine.revision());
    engine.control("stop extension").unwrap();
    let late = drain(&mut engine);
    assert_eq!(late.len(), 1);
    assert_eq!(late[0].as_ref().err().copied(), Some("stale_ticket"));
    assert_eq!((engine.state.clone(), engine.revision()), committed);
    let polled = serde_json::to_value(engine.executions()).unwrap();
    assert_eq!(polled["observed"], 3);
    assert_eq!(polled["samples"][0]["kind"], "extension");
    assert!(polled["samples"][0]["error"].is_null());
    assert!(polled["samples"][0]["subject"].is_null());
    assert!(polled["samples"][0]["request_id"].is_null());
    assert_eq!(engine.metrics().extension_failed, 1);
    assert!(engine.poll_extension().is_none());
    assert_eq!(serde_json::to_value(engine.executions()).unwrap(), polled);

    send(&mut engine, 2, "application while extension stopped").unwrap();
    engine.control("start extension").unwrap();
    send(&mut engine, 3, "cancelled").unwrap();
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    let committed = (engine.state.clone(), engine.revision());
    engine.shutdown_extension().unwrap();
    let shut_down = serde_json::to_value(engine.executions()).unwrap();
    assert_eq!(shut_down["observed"], 6);
    assert_eq!(shut_down["samples"][0]["kind"], "extension");
    assert_eq!(shut_down["samples"][0]["error"], "worker_cancelled");
    assert_eq!((engine.state.clone(), engine.revision()), committed);
    assert_eq!(engine.metrics().extension_failed, 1);
    assert!(engine.inflight.is_none() && engine.queue.is_empty());
    engine.shutdown_extension().unwrap();
    assert!(engine.poll_extension().is_none());
    assert_eq!(
        serde_json::to_value(engine.executions()).unwrap(),
        shut_down
    );

    send(&mut engine, 4, "fresh").unwrap();
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    let recovered_commits = drain(&mut engine);
    assert_eq!(recovered_commits.len(), 1);
    assert!(recovered_commits[0].is_ok());
    let recovered = serde_json::to_value(engine.executions()).unwrap();
    assert_eq!(recovered["observed"], 9);
    assert_eq!(recovered["samples"][0]["kind"], "application_invocation");
    assert!(recovered["samples"][0]["subject"].is_null());
    assert!(recovered["samples"][0]["request_id"].is_null());
    assert!(recovered["samples"][0]["error"].is_null());
    assert_eq!(engine.state["count"], 5);
    assert_eq!(engine.metrics().extension_committed, 1);
    engine.shutdown_extension().unwrap();
    assert_eq!(
        serde_json::to_value(engine.executions()).unwrap(),
        recovered
    );
}

// These values exercise ownership and pairing through the actual ServerError
// conversion. They are synthetic progress, not an observed worker deadline.
fn diagnostic_deadline_report(elapsed_ms: u64) -> ekdys_executor::DeadlineReport {
    ekdys_executor::DeadlineReport {
        stage: ekdys_executor::DeadlineStage::Exchange,
        elapsed_ms,
        spawn_started_ms: Some(2),
        spawn_finished_ms: Some(5),
        request_frame_bytes: 128,
        request_written: 128,
        response_received: 48,
        response_frame_bytes: Some(48),
        response_eof: true,
        worker_exited: false,
    }
}

#[cfg(unix)]
#[test]
fn application_runtime_diagnostics_pair_each_failure_and_survive_explicit_recovery() {
    let report = diagnostic_deadline_report(1_001);
    let observed_deadline = Arc::new(Mutex::new(None));
    let observed = Arc::clone(&observed_deadline);
    let fail_restart = Arc::new(AtomicBool::new(false));
    let restart = Arc::clone(&fail_restart);
    let closed = Arc::new(AtomicBool::new(false));
    let revoke = Arc::clone(&closed);
    let evaluate: Arc<Evaluation> = Arc::new(move |_, raw, _, execution_report| {
        let event = parse_json(raw).unwrap()["event"].clone();
        if event["value"] == "deadline" {
            // One real parent deadline, with only the executor-owned direct
            // child. The stopped shell creates no descendant or socket listener.
            let mut command = ekdys_executor::WorkerCommand::new("/bin/sh");
            command.args(["-c", "kill -STOP \"$$\""]);
            return ekdys_executor::execute(
                command,
                "application",
                raw,
                Duration::from_millis(80),
                &Cancellation::default(),
                execution_report,
            )
            .map_err(|error| {
                let error = ServerError::from(error);
                *observed.lock().unwrap() = Some(error);
                error
            });
        }
        if event.is_null() && restart.load(Ordering::Acquire) {
            return Err(ekdys_executor::ExecutorError::DeadlineExceeded(report).into());
        }
        if event["value"] == "script-error" {
            return Err("script_execution".into());
        }
        if event["value"] == "close-during-call" {
            revoke.store(true, Ordering::Release);
        }
        Ok(application_output(raw))
    });
    let mut engine = crate::test_support::engine(
        application(),
        None,
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let initial = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 1, "normal business before failure").unwrap();
    let committed = (engine.state.clone(), engine.view.clone(), engine.revision());
    let deadline = send(&mut engine, 2, "deadline").err();
    let preserved = (engine.state.clone(), engine.view.clone(), engine.revision());
    let deadline_metrics = serde_json::to_value(engine.metrics()).unwrap();
    let invalid_request = engine.dispatch("subject:1", "{invalid").err();
    let stale_request = engine
        .dispatch("subject:1", &input(3, 1, "old declaration"))
        .err();
    let before_apply_metrics = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 4, "new legal operation after deadline").unwrap();
    let recovered_metrics = serde_json::to_value(engine.metrics()).unwrap();
    let invalid_output = send(&mut engine, 5, "invalid-output").err();
    let invalid_output_metrics = serde_json::to_value(engine.metrics()).unwrap();
    let script_error = send(&mut engine, 6, "script-error").err();
    let script_metrics = serde_json::to_value(engine.metrics()).unwrap();
    let close_request = input(7, engine.revision(), "close-during-call");
    let session_error = engine
        .dispatch_connected(
            "subject:1",
            &close_request,
            &RequestControl::new(
                &closed,
                Instant::now() + Duration::from_secs(2),
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            ),
        )
        .err();
    let session_metrics = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 8, "explicit fresh operation after closed call").unwrap();
    engine.control("stop app").unwrap();
    fail_restart.store(true, Ordering::Release);
    let restart_failure = engine.control("start app").err();
    let failed_restart_metrics = serde_json::to_value(engine.metrics()).unwrap();
    let failed_restart_state = (
        engine.state.clone(),
        engine.view.clone(),
        engine.host.status("dev.test.application").unwrap().state,
    );
    fail_restart.store(false, Ordering::Release);
    engine.control("start app").unwrap();
    send(&mut engine, 9, "normal business after explicit restart").unwrap();
    let final_metrics = serde_json::to_value(engine.metrics()).unwrap();
    let final_state = engine.state.clone();
    let floor = engine.request_floor("subject:1");
    let cleanup = engine.shutdown_extension();
    drop(engine);
    let mut fresh = self::engine(false);
    send(
        &mut fresh,
        1,
        "separate engine starts without old diagnosis",
    )
    .unwrap();
    let fresh_metrics = serde_json::to_value(fresh.metrics()).unwrap();
    let fresh_cleanup = fresh.shutdown_extension();
    drop(fresh);
    let observed = observed_deadline.lock().unwrap().take();

    // All business, recovery and owner cleanup complete before the new schema
    // assertions, so the old-production red cannot abandon a later operation.
    cleanup.unwrap();
    fresh_cleanup.unwrap();
    let observed = observed.expect("the application reached its actual executor failure");
    assert_eq!(observed.code(), "worker_deadline_exceeded");
    let actual_report = observed
        .deadline_report()
        .expect("the host deadline has progress");
    assert!(actual_report.elapsed_ms >= 80);
    let deadline_error = json!({"code":observed.code(),"deadline_report":actual_report});
    assert!(initial["application_last_error"].is_null());
    assert_eq!(deadline, Some("worker_deadline_exceeded"));
    assert_eq!(preserved, committed);
    assert_eq!(deadline_metrics["application_last_error"], deadline_error);
    assert_eq!(invalid_request, Some("invalid_input"));
    assert_eq!(stale_request, Some("stale_revision"));
    assert_eq!(
        before_apply_metrics["application_last_error"],
        deadline_error
    );
    assert_eq!(recovered_metrics["application_last_error"], deadline_error);
    assert_eq!(invalid_output, Some("invalid_application_output"));
    assert_eq!(
        invalid_output_metrics["application_last_error"],
        json!({"code":"invalid_application_output","deadline_report":null})
    );
    assert_eq!(script_error, Some("script_execution"));
    assert_eq!(
        script_metrics["application_last_error"],
        json!({"code":"script_execution","deadline_report":null})
    );
    assert_eq!(session_error, Some("session_closed"));
    assert_eq!(
        session_metrics["application_last_error"],
        json!({"code":"session_closed","deadline_report":null})
    );
    assert_eq!(restart_failure, Some("worker_deadline_exceeded"));
    let restart_error = json!({"code":"worker_deadline_exceeded","deadline_report":report});
    assert_eq!(
        failed_restart_metrics["application_last_error"],
        restart_error
    );
    assert_eq!(
        failed_restart_state,
        (Value::Null, None, PluginState::Disabled)
    );
    assert_eq!(final_metrics["application_last_error"], restart_error);
    assert_eq!(final_state, json!({"count":1}));
    assert_eq!(floor, Ok(9));
    assert!(final_metrics["extension_last_error"].is_null());
    assert!(fresh_metrics["application_last_error"].is_null());
    assert!(fresh_metrics["extension_last_error"].is_null());
}

#[test]
fn extension_runtime_diagnostics_follow_final_delivery_and_shutdown_without_stale_reports() {
    let worker_report = diagnostic_deadline_report(1_002);
    let application_report = diagnostic_deadline_report(1_003);
    let shutdown_report = diagnostic_deadline_report(1_004);
    let (entered, started) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    let released = Mutex::new(released);
    let evaluate: Arc<Evaluation> = Arc::new(move |source, raw, cancellation, _| {
        let event = parse_json(raw).unwrap()["event"].clone();
        if source.source == "application" {
            if event["kind"] == "invoke" && event["value"] == "application-deadline" {
                return Err(
                    ekdys_executor::ExecutorError::DeadlineExceeded(application_report).into(),
                );
            }
            let mut output = parse_json(&application_output(raw)).unwrap();
            output["view"]["inputBinding"] = json!("declaration");
            if !event.is_null() {
                output["events"][0]["payload"]["mode"] = event["value"].clone();
            }
            return Ok(output.to_string());
        }
        let mode = event["payload"]["mode"].as_str().unwrap();
        match mode {
            "own-deadline" => {
                return Err(ekdys_executor::ExecutorError::DeadlineExceeded(worker_report).into());
            }
            "malformed" => return Ok("{}".into()),
            "panic" => panic!("synthetic extension diagnostic panic"),
            "revoked" => {
                entered.send(()).map_err(|_| "test_observer_closed")?;
                released
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2))
                    .map_err(|_| "test_gate_timeout")?;
            }
            "shutdown-deadline" | "shutdown-cancelled" | "shutdown-panic" => {
                let until = Instant::now() + Duration::from_secs(2);
                while !cancellation.is_cancelled() {
                    if Instant::now() >= until {
                        return Err("test_gate_timeout".into());
                    }
                    thread::yield_now();
                }
                return match mode {
                    "shutdown-deadline" => {
                        Err(ekdys_executor::ExecutorError::DeadlineExceeded(shutdown_report).into())
                    }
                    "shutdown-cancelled" => Err("worker_cancelled".into()),
                    _ => panic!("synthetic shutdown diagnostic panic"),
                };
            }
            _ => {}
        }
        let value = if mode == "application-deadline" {
            "application-deadline"
        } else {
            "normal extension reply"
        };
        Ok(json!({"eventVersion":1,"invocation":{"action":"append","value":value}}).to_string())
    });
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let initial = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 1, "own-deadline").unwrap();
    let accepted = (engine.state.clone(), engine.revision());
    let worker_failure = drain(&mut engine);
    let worker_preserved = (engine.state.clone(), engine.revision());
    let worker_metrics = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 2, "success").unwrap();
    let success = drain(&mut engine);
    let success_metrics = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 3, "application-deadline").unwrap();
    let invoke_accepted = (engine.state.clone(), engine.revision());
    let invocation_failure = drain(&mut engine);
    let invoke_preserved = (engine.state.clone(), engine.revision());
    let invocation_metrics = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 4, "malformed").unwrap();
    let malformed = drain(&mut engine);
    let malformed_metrics = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 5, "panic").unwrap();
    let panicked = drain(&mut engine);
    let panic_metrics = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 6, "revoked").unwrap();
    let entered = started.recv_timeout(Duration::from_secs(2));
    engine.control("revoke read").unwrap();
    let released = release.send(());
    let revoked = drain(&mut engine);
    let revoked_metrics = serde_json::to_value(engine.metrics()).unwrap();
    engine.approve_extension(Capability::EventRead).unwrap();
    engine.control("start extension").unwrap();
    send(&mut engine, 7, "success").unwrap();
    let recovered = drain(&mut engine);
    send(&mut engine, 8, "shutdown-deadline").unwrap();
    let shutdown_failure = engine.shutdown_extension();
    let shutdown_metrics = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 9, "shutdown-cancelled").unwrap();
    let cancelled = engine.shutdown_extension();
    let cancelled_metrics = serde_json::to_value(engine.metrics()).unwrap();
    send(&mut engine, 10, "shutdown-panic").unwrap();
    let shutdown_panic = engine.shutdown_extension();
    let shutdown_panic_metrics = serde_json::to_value(engine.metrics()).unwrap();
    let released_owners = engine.inflight.is_none() && engine.queue.is_empty();
    drop(engine);
    let mut fresh = self::engine(true);
    send(&mut fresh, 1, "normal operation in a separate engine").unwrap();
    let fresh_result = drain(&mut fresh);
    let fresh_metrics = serde_json::to_value(fresh.metrics()).unwrap();
    let fresh_shutdown = fresh.shutdown_extension();
    drop(fresh);

    // Join/cancel every lane and finish a fresh business journey before checking
    // the added metric fields against the old implementation.
    entered.unwrap();
    released.unwrap();
    fresh_shutdown.unwrap();
    assert!(released_owners);
    assert!(initial["application_last_error"].is_null());
    assert!(initial["extension_last_error"].is_null());
    assert_eq!(worker_failure.len(), 1);
    assert_eq!(
        worker_failure[0].as_ref().err().copied(),
        Some("worker_deadline_exceeded")
    );
    assert_eq!(worker_preserved, accepted);
    let worker_error = json!({"code":"worker_deadline_exceeded","deadline_report":worker_report});
    assert_eq!(worker_metrics["extension_last_error"], worker_error);
    assert!(worker_metrics["application_last_error"].is_null());
    assert_eq!(success.len(), 1);
    assert!(success[0].is_ok());
    assert_eq!(success_metrics["extension_last_error"], worker_error);
    assert_eq!(invocation_failure.len(), 1);
    assert_eq!(
        invocation_failure[0].as_ref().err().copied(),
        Some("worker_deadline_exceeded")
    );
    assert_eq!(invoke_preserved, invoke_accepted);
    let invocation_error =
        json!({"code":"worker_deadline_exceeded","deadline_report":application_report});
    assert_eq!(
        invocation_metrics["application_last_error"],
        invocation_error
    );
    assert_eq!(invocation_metrics["extension_last_error"], invocation_error);
    assert_eq!(
        malformed[0].as_ref().err().copied(),
        Some("invalid_extension_output")
    );
    assert_eq!(
        malformed_metrics["extension_last_error"],
        json!({"code":"invalid_extension_output","deadline_report":null})
    );
    assert_eq!(
        malformed_metrics["application_last_error"],
        invocation_error
    );
    assert_eq!(
        panicked[0].as_ref().err().copied(),
        Some("extension_panicked")
    );
    assert_eq!(
        panic_metrics["extension_last_error"],
        json!({"code":"extension_panicked","deadline_report":null})
    );
    assert_eq!(revoked[0].as_ref().err().copied(), Some("stale_ticket"));
    assert_eq!(
        revoked_metrics["extension_last_error"],
        json!({"code":"stale_ticket","deadline_report":null})
    );
    assert_eq!(recovered.len(), 1);
    assert!(recovered[0].is_ok());
    assert_eq!(shutdown_failure, Err("worker_deadline_exceeded"));
    assert_eq!(
        shutdown_metrics["extension_last_error"],
        json!({"code":"worker_deadline_exceeded","deadline_report":shutdown_report})
    );
    assert_eq!(cancelled, Ok(()));
    assert_eq!(
        cancelled_metrics["extension_last_error"],
        shutdown_metrics["extension_last_error"]
    );
    assert_eq!(
        cancelled_metrics["extension_failed"],
        shutdown_metrics["extension_failed"]
    );
    assert_eq!(shutdown_panic, Err("extension_panicked"));
    assert_eq!(
        shutdown_panic_metrics["extension_last_error"],
        json!({"code":"extension_panicked","deadline_report":null})
    );
    assert_eq!(
        shutdown_panic_metrics["application_last_error"],
        invocation_error
    );
    assert_eq!(fresh_result.len(), 1);
    assert!(fresh_result[0].is_ok());
    assert!(fresh_metrics["application_last_error"].is_null());
    assert!(fresh_metrics["extension_last_error"].is_null());
}

#[test]
fn public_view_exact_fields_unicode_and_boundaries() {
    let mut view = declaration();
    view["text"] = json!("字".repeat(85) + "a");
    view["input"]["label"] = json!("字".repeat(42) + "ab");
    view["items"] = json!(
        (0..16)
            .map(|n| json!({"id":format!("item-{n}"),"text":"字".repeat(230)}))
            .collect::<Vec<_>>()
    );
    assert!(validate_view(&view).is_ok());
    let mut invalid = view.clone();
    invalid["text"] = json!("x".repeat(257));
    assert!(validate_view(&invalid).is_err());
    for invalid_input in [
        json!({"id":"append","label":" ","maxBytes":512}),
        json!({"id":"append","label":"A","maxBytes":2049}),
        json!({"id":"append","label":"A","maxBytes":1.5}),
        json!({"id":"A","label":"A","maxBytes":1}),
        json!({"id":"append","label":"A","maxBytes":1,"html":"unsafe"}),
    ] {
        let mut invalid = view.clone();
        invalid["input"] = invalid_input;
        assert!(validate_view(&invalid).is_err());
    }
    for path in ["text", "inputBinding", "items", "input"] {
        let mut invalid = view.clone();
        invalid.as_object_mut().unwrap().remove(path);
        assert!(validate_view(&invalid).is_err());
    }
    let mut invalid = view.clone();
    invalid["items"][1]["id"] = invalid["items"][0]["id"].clone();
    assert!(validate_view(&invalid).is_err());
    let mut invalid = view.clone();
    invalid["items"][0]["text"] = json!("x".repeat(769));
    assert!(validate_view(&invalid).is_err());
    let mut invalid = view.clone();
    invalid["text"] = json!("line\ncontent");
    assert!(validate_view(&invalid).is_err());
    let mut invalid = view;
    invalid["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"extra","text":"x"}));
    assert!(validate_view(&invalid).is_err());
}

#[test]
fn shared_view_fixtures_match_typescript() {
    let fixtures: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/event-views.json"
    )))
    .unwrap();
    for fixture in fixtures {
        let accepted = parse_json(fixture["text"].as_str().unwrap())
            .ok()
            .is_some_and(|value| validate_view(&value).is_ok());
        assert_eq!(
            accepted,
            fixture["valid"].as_bool().unwrap(),
            "{}",
            fixture["name"]
        );
    }
}

#[test]
fn integer_valued_float_view_uses_the_typescript_serialized_budget() {
    let mut view = declaration();
    view["text"] = json!("t".repeat(256));
    view["input"]["label"] = json!("L".repeat(128));
    view["items"] = json!(
        (0..16)
            .map(|n| json!({"id": format!("item-{n}"), "text": "\"".repeat(600)}))
            .collect::<Vec<_>>()
    );
    let mut remaining = 20_480 - view.to_string().len();
    for item in view["items"].as_array_mut().unwrap() {
        let added = remaining.min(168);
        item["text"] = json!(format!("{}{}", "\"".repeat(600), "x".repeat(added)));
        remaining -= added;
    }
    assert_eq!(remaining, 0);
    assert_eq!(view.to_string().len(), 20_480);
    let raw = view
        .to_string()
        .replace("\"maxBytes\":512", "\"maxBytes\":512.0");
    assert_eq!(raw.len(), 20_482);
    let parsed = parse_json(&raw).unwrap();
    assert!(validate_view(&parsed).is_ok());

    let output = format!("{{\"eventVersion\":1,\"state\":null,\"view\":{raw},\"events\":[]}}");
    let mut oversized = view.clone();
    let last_text = oversized["items"][15]["text"].as_str().unwrap();
    oversized["items"][15]["text"] = json!(format!("{last_text}x"));
    assert!(oversized["items"][15]["text"].as_str().unwrap().len() <= 768);
    assert_eq!(oversized.to_string().len(), 20_481);
    let oversized_output =
        json!({"eventVersion":1,"state":null,"view":oversized,"events":[]}).to_string();
    let mut engine = crate::test_support::engine(
        application(),
        None,
        Duration::from_secs(900),
        Arc::new(move |_, input, _, _| {
            Ok(
                if parse_json(input).unwrap()["event"]["value"] == "view-over" {
                    oversized_output.clone()
                } else {
                    output.clone()
                },
            )
        }),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let committed = engine.view().unwrap().clone();
    assert_eq!(committed.to_string().len(), 20_480);
    assert_eq!(committed["inputBinding"].as_str(), Some("view"));
    assert_eq!(committed["input"]["maxBytes"].as_u64(), Some(512));
    let revisions = (engine.revision(), engine.input_revision());
    assert_eq!(
        send(&mut engine, 1, "view-over").err(),
        Some("invalid_view")
    );
    assert_eq!(engine.view().unwrap(), &committed);
    assert!(engine.state.is_null());
    assert_eq!((engine.revision(), engine.input_revision()), revisions);
    assert_eq!(engine.request_floor("subject:1"), Ok(1));
    assert!(engine.queue.is_empty());
    assert!(engine.inflight.is_none());
    assert_eq!(send(&mut engine, 2, "corrected view").unwrap().revision, 2);
    assert_eq!(engine.view().unwrap(), &committed);
    assert_eq!(
        engine.view().unwrap()["inputBinding"].as_str(),
        Some("view")
    );
    assert_eq!(
        engine.view().unwrap()["input"]["maxBytes"].as_u64(),
        Some(512)
    );
}

#[test]
fn serialized_state_and_emission_limits_reject_without_commit_then_fresh_inputs_recover() {
    fn padded(mut value: Value, maximum: usize) -> Value {
        let padding = maximum - value.to_string().len();
        let body = value["body"].as_str().unwrap();
        value["body"] = json!(format!("{body}{}", "x".repeat(padding)));
        assert_eq!(value.to_string().len(), maximum);
        value
    }

    // Byte counts include JSON escapes, UTF-8, object syntax and numeric forms.
    let exact_state = padded(
        json!({"body":"中🙂\"\\\u{0001}","fraction":1.25,"integer":MAX_INTEGER,"flags":[true,false,null]}),
        20_480,
    );
    let exact_payload = padded(json!({"body":"中🙂\"\\\n","number":-0.5}), 2_048);
    let state = exact_state.clone();
    let payload = exact_payload.clone();
    let mut engine = crate::test_support::engine(
        application(),
        None,
        Duration::from_secs(900),
        Arc::new(move |_, input, _, _| {
            let input = parse_json(input).unwrap();
            if input["event"].is_null() {
                return Ok(application_output(&input.to_string()));
            }
            let operation = input["event"]["value"].as_str().unwrap();
            let mut output = json!({"eventVersion":1,"state":state,"view":declaration(),
                "events":[{"topic":"changed","payload":payload}]});
            if operation == "state-and-view-over" {
                let body = output["state"]["body"].as_str().unwrap();
                output["state"]["body"] = json!(format!("{body}x"));
            }
            if matches!(operation, "payload-over" | "view-and-payload-over") {
                let body = output["events"][0]["payload"]["body"].as_str().unwrap();
                output["events"][0]["payload"]["body"] = json!(format!("{body}x"));
            }
            if matches!(operation, "state-and-view-over" | "view-and-payload-over") {
                output["view"]["inputBinding"] = json!("unsupported");
            }
            // The raw output budget also counts legal JSON whitespace. Keep
            // valid field budgets at the exact outer limit, then cross it by
            // one byte without changing any parsed field.
            let raw = output.to_string();
            let extra = usize::from(operation == "output-over");
            Ok(format!("{raw}{}", " ".repeat(45_056 - raw.len() + extra)))
        }),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "exact budgets").unwrap();
    assert_eq!(engine.state, exact_state);
    let mut request = 2;
    for (operation, expected) in [
        ("output-over", "invalid_application_output"),
        ("state-and-view-over", "invalid_application_output"),
        ("payload-over", "invalid_application_output"),
        ("view-and-payload-over", "invalid_view"),
    ] {
        let view = engine.view().unwrap().clone();
        let revisions = (engine.revision(), engine.input_revision());
        assert_eq!(send(&mut engine, request, operation).err(), Some(expected));
        assert_eq!(engine.state, exact_state);
        assert_eq!(engine.view().unwrap(), &view);
        assert_eq!((engine.revision(), engine.input_revision()), revisions);
        assert_eq!(engine.request_floor("subject:1"), Ok(request));
        assert_eq!(
            send(&mut engine, request, "cannot replay rejected input").err(),
            Some("request_repeated")
        );
        assert!(engine.queue.is_empty());
        assert!(engine.inflight.is_none());
        request += 1;
        assert_eq!(
            send(&mut engine, request, "corrected output")
                .unwrap()
                .revision,
            revisions.0 + 1
        );
        assert_eq!(engine.state, exact_state);
        request += 1;
    }
    assert_eq!(exact_payload.to_string().len(), 2_048);
    let executions = engine.metrics().application_execution.count;
    let revision = engine.revision();
    engine
        .host
        .decide(
            "dev.test.application",
            Capability::AppHandle,
            Consent::Deny,
            Duration::from_secs(900),
        )
        .unwrap();
    assert_eq!(
        send(&mut engine, request, "valid but revoked").err(),
        Some("plugin_disabled")
    );
    assert_eq!(engine.metrics().application_execution.count, executions);
    assert_eq!(engine.state, exact_state);
    assert_eq!(engine.revision(), revision);
    assert!(engine.queue.is_empty());
    assert!(engine.inflight.is_none());
}

#[test]
fn rejection_preserves_state_and_duplicate_ids_are_spent() {
    let mut engine = engine(false);
    assert_eq!(engine.request_floor("subject:1"), Ok(0));
    assert_eq!(
        send(&mut engine, 1, "invalid-output").err(),
        Some("invalid_application_output")
    );
    assert_eq!(engine.revision(), 1);
    assert_eq!(engine.request_floor("subject:1"), Ok(1));
    assert_eq!(engine.request_floor("subject:2"), Ok(0));
    assert_eq!(engine.request_floor("forged"), Err("invalid_subject"));
    assert_eq!(engine.state, json!({"count":0}));
    assert_eq!(
        send(&mut engine, 1, "again").err(),
        Some("request_repeated")
    );
    let commit = send(&mut engine, 2, "valid").unwrap();
    assert_eq!((commit.request_id, commit.revision), (2, 2));
    assert_eq!(engine.state, json!({"count":1}));
    assert_eq!(
        engine.dispatch("subject:2", &input(1, 1, "stale")).err(),
        Some("stale_revision")
    );
    assert_eq!(engine.revision(), 2);
    let mut forged = parse_json(&input(3, 2, "forged")).unwrap();
    forged["source"] = json!("subject:2");
    assert_eq!(
        engine.dispatch("subject:1", &forged.to_string()).err(),
        Some("invalid_input")
    );
    assert_eq!(
        engine.dispatch("forged", &input(3, 2, "x")).err(),
        Some("invalid_subject")
    );
    assert!(
        engine
            .dispatch(
                "subject:1",
                &input(3, 2, "x").replace("\"version\":1", "\"version\":1,\"version\":1")
            )
            .is_err()
    );
    assert_eq!(engine.metrics().accepted, 1);
}

#[test]
fn connection_revocation_during_evaluation_prevents_state_and_event_commit() {
    let closed = Arc::new(AtomicBool::new(false));
    let revoke = Arc::clone(&closed);
    let evaluate: Arc<Evaluation> = Arc::new(move |_, input, _, _| {
        let output = application_output(input);
        if parse_json(input).unwrap()["event"]["value"] == "invalidate" {
            revoke.store(true, Ordering::Release);
        }
        Ok(output)
    });
    let mut engine = crate::test_support::engine(
        application(),
        None,
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
    )
    .unwrap();
    assert_eq!(
        engine
            .dispatch_connected(
                "subject:1",
                &input(1, 1, "invalidate"),
                &RequestControl::new(
                    &closed,
                    Instant::now() + Duration::from_secs(1),
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(1),
                ),
            )
            .err(),
        Some("session_closed")
    );
    assert_eq!(engine.state, json!({"count":0}));
    assert_eq!(engine.revision(), 1);
    assert!(engine.queue.is_empty());
    let fresh = AtomicBool::new(false);
    assert_eq!(
        engine
            .dispatch_connected(
                "subject:1",
                &input(2, 1, "valid"),
                &RequestControl::new(
                    &fresh,
                    Instant::now(),
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(1),
                ),
            )
            .err(),
        Some("session_closed")
    );
    assert!(
        engine
            .dispatch_connected(
                "subject:1",
                &input(2, 1, "valid"),
                &RequestControl::new(
                    &fresh,
                    Instant::now() + Duration::from_secs(1),
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(1),
                ),
            )
            .is_ok()
    );
}

#[test]
fn input_bytes_numbers_and_exhaustion_reject_before_commit() {
    let mut engine = engine(false);
    assert!(send(&mut engine, 1, &("字".repeat(170) + "ab")).is_ok());
    assert_eq!(
        send(&mut engine, 2, &("字".repeat(170) + "abc")).err(),
        Some("input_too_large_or_invalid")
    );
    assert!(
        engine
            .dispatch(
                "subject:1",
                &input(3, 2, "x").replace("\"id\":3", "\"id\":9007199254740992")
            )
            .is_err()
    );
    assert!(
        engine
            .dispatch(
                "subject:1",
                &input(3, 2, "x").replace("\"revision\":2", "\"revision\":2.5")
            )
            .is_err()
    );
    engine.revision = MAX_INTEGER;
    assert_eq!(send(&mut engine, 3, "x").err(), Some("revision_exhausted"));
    assert_eq!(engine.state, json!({"count":1}));
}

#[test]
fn extension_is_optional_and_feedback_stops_at_depth_one() {
    let mut engine = engine(true);
    assert_eq!(engine.metrics().extension_last_error, None);
    send(&mut engine, 1, "synthetic").unwrap();
    let results = drain(&mut engine);
    assert_eq!(results.len(), 1);
    assert!(results[0].is_ok());
    assert_eq!(engine.state, json!({"count":2}));
    assert_eq!(engine.metrics().extension_committed, 1);
    engine.control("stop extension").unwrap();
    send(&mut engine, 2, "continues").unwrap();
    assert!(engine.inflight.is_none());
    assert_eq!(engine.state, json!({"count":3}));
    engine.control("start extension").unwrap();
    send(&mut engine, 3, "resumes").unwrap();
    assert_eq!(drain(&mut engine).len(), 1);
    assert_eq!(engine.metrics().extension_failed, 0);
    assert_eq!(engine.metrics().extension_last_error, None);

    let mut without_extension = self::engine(false);
    send(&mut without_extension, 1, "application only").unwrap();
    assert!(drain(&mut without_extension).is_empty());
    assert_eq!(without_extension.metrics().extension_failed, 0);
    assert_eq!(without_extension.metrics().extension_last_error, None);
}

#[test]
fn extension_cannot_call_removed_unknown_or_over_budget_public_input() {
    for (declaration, expected) in [
        (Value::Null, "input_unavailable"),
        (
            json!({"id":"other","label":"Other","maxBytes":512}),
            "unknown_action",
        ),
        (
            json!({"id":"append","label":"Append","maxBytes":1}),
            "input_too_large_or_invalid",
        ),
    ] {
        let evaluate: Arc<Evaluation> = Arc::new(move |source, input, _, _| {
            if source.source != "application" {
                return Ok(json!({"eventVersion":1,"invocation":{"action":"append","value":"synthetic response"}}).to_string());
            }
            let mut output = parse_json(&application_output(input)).unwrap();
            if !parse_json(input).unwrap()["event"].is_null() {
                output["view"]["input"] = declaration.clone();
            }
            Ok(output.to_string())
        });
        let mut engine = crate::test_support::engine(
            application(),
            Some(extension()),
            Duration::from_secs(900),
            evaluate,
            crate::test_support::subject_ids(),
        )
        .unwrap();
        send(&mut engine, 1, "synthetic").unwrap();
        let revision = engine.revision();
        let results = drain(&mut engine);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].as_ref().err().copied(), Some(expected));
        assert_eq!(engine.revision(), revision);
        assert_eq!(engine.state, json!({"count":1}));
        assert_eq!(engine.metrics().extension_committed, 0);
        assert_eq!(engine.metrics().extension_failed, 1);
        assert_eq!(engine.metrics().extension_last_error, Some(expected.into()));
    }
}

fn gated_evaluator(
    started: Arc<AtomicBool>,
    release: Arc<AtomicBool>,
    input_binding: &'static str,
) -> Arc<Evaluation> {
    Arc::new(move |source, input, cancellation, _| {
        if source.source == "application" {
            let mut output = parse_json(&application_output(input)).unwrap();
            output["view"]["inputBinding"] = json!(input_binding);
            return Ok(output.to_string());
        }
        started.store(true, Ordering::SeqCst);
        while !release.load(Ordering::SeqCst) && !cancellation.is_cancelled() {
            thread::yield_now();
        }
        // Deliberately return a successful stale result; the trusted engine must
        // reject it even if a worker finishes concurrently with cancellation.
        Ok(json!({"eventVersion":1,"invocation":{"action":"append","value":"stale"}}).to_string())
    })
}

#[test]
fn authorization_lock_cancels_delivery_and_requires_explicit_recovery() {
    let started = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(true));
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        gated_evaluator(Arc::clone(&started), Arc::clone(&release), "declaration"),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "normal response before locking").unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    assert_eq!(engine.state["count"], 2);
    assert_management_status(&engine, "enabled", None, Some(("enabled", None)));

    started.store(false, Ordering::SeqCst);
    release.store(false, Ordering::SeqCst);
    send(&mut engine, 2, "inflight before locking").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !started.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "extension did not start");
        thread::yield_now();
    }
    send(&mut engine, 3, "queued before locking").unwrap();
    assert_eq!(engine.queue.len(), 1);
    let worker = engine.inflight.as_ref().unwrap().thread.thread().id();
    let revision = engine.revision();
    let input_revision = engine.input_revision();
    let execution = engine.metrics().application_execution;
    let generations = ["dev.test.application", "dev.test.extension"]
        .map(|id| engine.host.status(id).unwrap().generation);

    // The Host revokes authority first. Cancellation only signals the existing
    // owner; a successful late worker result must still fail final validation.
    for _ in 0..2 {
        assert_eq!(
            engine.control("lock authorization"),
            Ok(ControlEffect::ApplicationChanged)
        );
        assert!(engine.host.authorization_locked());
        assert!(engine.state.is_null());
        assert!(engine.view.is_none());
        assert!(engine.queue.is_empty());
        let flight = engine.inflight.as_ref().unwrap();
        assert_eq!(flight.thread.thread().id(), worker);
        assert!(flight.cancellation.is_cancelled());
        assert_eq!(
            engine.check_delivery(&flight.delivery.tickets),
            Err("authorization_locked")
        );
        assert_eq!(
            (
                engine.revision(),
                engine.input_revision(),
                engine.highest_request.as_ref()
            ),
            (revision, input_revision, [3, 0].as_slice())
        );
        assert_eq!(
            ["dev.test.application", "dev.test.extension"].map(|id| engine
                .host
                .status(id)
                .unwrap()
                .generation),
            generations
        );
        assert_management_status(
            &engine,
            "disabled",
            Some("authorization_locked"),
            Some(("disabled", Some("authorization_locked"))),
        );
    }
    assert_eq!(
        engine.approve_application(Capability::AppHandle),
        Err("authorization_locked")
    );
    for capability in EXTENSION_CAPS {
        assert_eq!(
            engine.approve_extension(capability),
            Err("authorization_locked")
        );
    }
    for command in ["start app", "start extension"] {
        assert_eq!(engine.control(command), Err("authorization_locked"));
    }
    assert_eq!(
        send(&mut engine, 4, "input while authorization is locked").err(),
        Some("authorization_locked")
    );
    assert_eq!(engine.metrics().application_execution, execution);
    assert_eq!(engine.metrics().extension_committed, 1);
    assert_eq!(engine.metrics().extension_failed, 0);

    // Unlock changes only the lock. Neither old grants, application data nor
    // enabled states are restored, and an observed request ID remains spent.
    assert_eq!(
        engine.control("unlock authorization"),
        Ok(ControlEffect::ApplicationChanged)
    );
    assert!(!engine.host.authorization_locked());
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert!(engine.queue.is_empty());
    assert_eq!(
        (
            engine.revision(),
            engine.input_revision(),
            engine.highest_request.as_ref()
        ),
        (revision, input_revision, [4, 0].as_slice())
    );
    assert_eq!(
        engine.inflight.as_ref().unwrap().thread.thread().id(),
        worker
    );
    assert_eq!(engine.metrics().application_execution, execution);
    assert_management_status(
        &engine,
        "disabled",
        Some("plugin_disabled"),
        Some(("disabled", Some("plugin_disabled"))),
    );
    assert_eq!(engine.control("start app"), Err("permission_denied"));
    assert_eq!(engine.control("start extension"), Err("plugin_disabled"));
    engine.approve_application(Capability::AppHandle).unwrap();
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert_eq!(engine.view().err(), Some("plugin_disabled"));
    assert_eq!(engine.metrics().application_execution, execution);
    engine.control("start app").unwrap();
    assert_eq!(engine.state["count"], 0);
    assert_eq!(engine.revision(), revision + 1);
    assert_eq!(engine.input_revision(), revision + 1);
    assert_eq!(engine.highest_request.as_ref(), [4, 0]);
    assert_eq!(engine.control("start extension"), Err("permission_denied"));
    send(&mut engine, 5, "application recovers before the extension").unwrap();
    assert_eq!(engine.state["count"], 1);
    assert!(engine.queue.is_empty());

    for (index, capability) in EXTENSION_CAPS.into_iter().enumerate() {
        engine.approve_extension(capability).unwrap();
        assert_management_status(
            &engine,
            "enabled",
            None,
            Some(("disabled", Some("plugin_disabled"))),
        );
        if index < EXTENSION_CAPS.len() - 1 {
            assert_eq!(engine.control("start extension"), Err("permission_denied"));
        }
    }
    engine.control("start extension").unwrap();
    assert_management_status(&engine, "enabled", None, Some(("enabled", None)));
    let recovered_revision = engine.revision();
    let recovered_execution = engine.metrics().application_execution;
    assert_eq!(
        engine.inflight.as_ref().unwrap().thread.thread().id(),
        worker
    );
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("stale_ticket")
    );
    assert_eq!(engine.state["count"], 1);
    assert_eq!(engine.revision(), recovered_revision);
    assert_eq!(engine.metrics().application_execution, recovered_execution);
    assert_eq!(engine.metrics().extension_failed, 1);
    assert!(engine.inflight.is_none());
    assert!(engine.queue.is_empty());

    release.store(true, Ordering::SeqCst);
    send(&mut engine, 6, "new response after explicit recovery").unwrap();
    let results = drain(&mut engine);
    assert_eq!(results.len(), 1);
    assert!(results[0].is_ok());
    assert_eq!(engine.state["count"], 3);
    assert_eq!(engine.highest_request.as_ref(), [6, 0]);
    assert_eq!(engine.metrics().extension_committed, 2);
    assert_eq!(engine.metrics().extension_failed, 1);
    assert!(engine.inflight.is_none());
    assert!(engine.queue.is_empty());
}

#[test]
fn authorization_lock_without_extension_does_not_restore_application_data() {
    let mut engine = engine(false);
    send(&mut engine, 1, "application input before locking").unwrap();
    let revision = engine.revision();
    let input_revision = engine.input_revision();
    let execution = engine.metrics().application_execution;
    engine.control("lock authorization").unwrap();
    assert!(engine.host.authorization_locked());
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert_management_status(&engine, "disabled", Some("authorization_locked"), None);
    engine.control("unlock authorization").unwrap();
    assert!(!engine.host.authorization_locked());
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert_eq!(
        (
            engine.revision(),
            engine.input_revision(),
            engine.highest_request.as_ref()
        ),
        (revision, input_revision, [1, 0].as_slice())
    );
    assert_eq!(engine.metrics().application_execution, execution);
    assert_management_status(&engine, "disabled", Some("plugin_disabled"), None);
    assert_eq!(engine.control("start app"), Err("permission_denied"));
    engine.approve_application(Capability::AppHandle).unwrap();
    assert_eq!(engine.view().err(), Some("plugin_disabled"));
    engine.control("start app").unwrap();
    assert_eq!(engine.state["count"], 0);
    send(
        &mut engine,
        2,
        "new application input after explicit recovery",
    )
    .unwrap();
    assert_eq!(engine.state["count"], 1);
    assert_eq!(engine.highest_request.as_ref(), [2, 0]);
    assert_management_status(&engine, "enabled", None, None);
}

#[test]
fn repeated_extension_start_preserves_inflight_and_queued_delivery() {
    let release = Arc::new(AtomicBool::new(false));
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        gated_evaluator(
            Arc::new(AtomicBool::new(false)),
            Arc::clone(&release),
            "declaration",
        ),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "inflight").unwrap();
    send(&mut engine, 2, "queued").unwrap();
    let generation = engine.host.status("dev.test.extension").unwrap().generation;
    assert_eq!(
        engine.control("start extension"),
        Err("extension_already_running")
    );
    assert_eq!(
        engine.host.status("dev.test.extension").unwrap().generation,
        generation
    );
    assert!(engine.inflight.is_some());
    assert_eq!(engine.queue.len(), 1);
    release.store(true, Ordering::SeqCst);
    let results = drain(&mut engine);
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(Result::is_ok));
    assert_eq!(engine.state, json!({"count": 4}));
    assert_eq!(engine.metrics().extension_committed, 2);
}

#[test]
fn slow_extension_mailbox_is_bounded_without_blocking_application() {
    let release = Arc::new(AtomicBool::new(false));
    let started = Arc::new(AtomicBool::new(false));
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        gated_evaluator(started, Arc::clone(&release), "declaration"),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    for id in 1..=12 {
        send(&mut engine, id, "synthetic").unwrap();
    }
    assert_eq!(engine.state, json!({"count":12}));
    assert_eq!(engine.queue.len(), 8);
    assert_eq!(engine.metrics().extension_dropped, 3);
    assert_eq!(engine.metrics().extension_queue_peak, 8);
    release.store(true, Ordering::SeqCst);
    assert_eq!(drain(&mut engine).len(), 9);
    assert_eq!(engine.state, json!({"count":21}));
}

#[test]
fn stop_revoke_and_application_restart_reject_inflight_results() {
    for command in [
        "stop extension",
        "revoke read",
        "revoke subscribe",
        "revoke invoke",
        "stop app",
    ] {
        let release = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicBool::new(false));
        let mut engine = crate::test_support::engine(
            application(),
            Some(extension()),
            Duration::from_secs(900),
            gated_evaluator(Arc::clone(&started), release, "view"),
            crate::test_support::subject_ids(),
        )
        .unwrap();
        send(&mut engine, 1, "synthetic").unwrap();
        send(&mut engine, 2, "queued").unwrap();
        engine.control(command).unwrap();
        if command == "stop app" {
            assert_eq!(engine.view().err(), Some("plugin_disabled"));
            engine.control("start app").unwrap();
        }
        let revision = engine.revision();
        let results = drain(&mut engine);
        assert_eq!(results.len(), 1);
        assert!(results[0].is_err());
        assert_eq!(engine.revision(), revision);
        assert!(engine.queue.is_empty());
        assert_eq!(engine.metrics().extension_failed, 1);
        assert_eq!(
            engine.metrics().extension_last_error,
            Some("stale_ticket".into())
        );
        if command.starts_with("revoke") {
            assert!(engine.control("start extension").is_err());
        }
        assert!(send(&mut engine, 3, "application remains available").is_ok());
        engine.control("stop extension").unwrap();
        drain(&mut engine);
    }
}

#[test]
fn failed_consumer_recovers_and_drop_cancels_owned_thread() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, _, _| {
        if source.source == "application" {
            return Ok(application_output(input));
        }
        match observed.fetch_add(1, Ordering::SeqCst) {
            0 | 5 => Ok(json!({"eventVersion":1,"invocation":null}).to_string()),
            1 => Err("script_execution".into()),
            2 => Ok("{}".into()),
            3 => panic!("synthetic extension panic"),
            4 => Ok(
                json!({"eventVersion":1,"invocation":{"action":"missing","value":"synthetic"}})
                    .to_string(),
            ),
            7 => Err("worker_deadline_exceeded".into()),
            _ => Ok(
                json!({"eventVersion":1,"invocation":{"action":"append","value":"recovered"}})
                    .to_string(),
            ),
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
    assert_eq!(engine.metrics().extension_last_error, None);
    send(&mut engine, 1, "normal no reply").unwrap();
    assert!(drain(&mut engine).is_empty());
    assert_eq!(engine.metrics().extension_last_error, None);
    for (index, code) in [
        "script_execution",
        "invalid_extension_output",
        "extension_panicked",
        "unknown_action",
    ]
    .into_iter()
    .enumerate()
    {
        send(&mut engine, index as u64 + 2, "accepted application input").unwrap();
        let revision = engine.revision();
        let state = engine.state.clone();
        let results = drain(&mut engine);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].as_ref().err().copied(), Some(code));
        assert_eq!(engine.revision(), revision);
        assert_eq!(engine.state, state);
        assert_eq!(engine.metrics().extension_failed, index as u64 + 1);
        assert_eq!(engine.metrics().extension_last_error, Some(code.into()));
        assert_eq!(engine.metrics().extension_inflight, 0);
    }
    send(&mut engine, 6, "recovered no reply").unwrap();
    assert!(drain(&mut engine).is_empty());
    assert_eq!(
        engine.metrics().extension_last_error,
        Some("unknown_action".into())
    );
    send(&mut engine, 7, "recovered invocation").unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    assert_eq!(engine.state, json!({"count":8}));
    assert_eq!(engine.metrics().extension_failed, 4);
    assert_eq!(engine.metrics().extension_committed, 1);
    assert_eq!(
        engine.metrics().extension_last_error,
        Some("unknown_action".into())
    );
    engine.control("stop extension").unwrap();
    send(&mut engine, 8, "application while extension stopped").unwrap();
    engine.control("start extension").unwrap();
    assert_eq!(engine.metrics().extension_failed, 4);
    assert_eq!(
        engine.metrics().extension_last_error,
        Some("unknown_action".into())
    );
    assert_eq!(calls.load(Ordering::SeqCst), 7);
    // Retain a new diagnosis even when a long-lived failure counter saturates.
    engine.metrics.extension_failed = u64::MAX;
    send(&mut engine, 9, "later failed attempt").unwrap();
    assert_eq!(
        drain(&mut engine)[0].as_ref().err().copied(),
        Some("worker_deadline_exceeded")
    );
    assert_eq!(engine.metrics().extension_failed, u64::MAX);
    assert_eq!(
        engine.metrics().extension_last_error,
        Some("worker_deadline_exceeded".into())
    );
    let started = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        gated_evaluator(Arc::clone(&started), release, "view"),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "drop").unwrap();
    let before = Instant::now();
    drop(engine);
    assert!(before.elapsed() < Duration::from_secs(2));
    assert!(started.load(Ordering::SeqCst));
}

#[test]
fn target_scope_and_lifetime_fail_closed() {
    assert!(
        crate::test_support::engine(
            application(),
            None,
            Duration::ZERO,
            evaluator(),
            crate::test_support::subject_ids()
        )
        .is_err()
    );
    assert!(
        crate::test_support::engine(
            application(),
            None,
            Duration::from_secs(901),
            evaluator(),
            crate::test_support::subject_ids()
        )
        .is_err()
    );
    let original = extension();
    let mut manifest = serde_json::to_value(original.manifest()).unwrap();
    for permission in manifest["permissions"].as_array_mut().unwrap() {
        permission["scope"] = json!("app:dev.test.other/main");
    }
    let wrong = admitted_package(&manifest.to_string(), original.source());
    assert!(
        crate::test_support::engine(
            application(),
            Some(wrong),
            Duration::from_secs(10),
            evaluator(),
            crate::test_support::subject_ids(),
        )
        .is_err()
    );
}

fn independent_evaluator() -> Arc<Evaluation> {
    let base = evaluator();
    Arc::new(move |source, input, cancellation, report| {
        let raw = base(source, input, cancellation, report)?;
        if source.source != "application" || raw == "{}" {
            return Ok(raw);
        }
        let input = parse_json(input).unwrap();
        let requested = input["event"]["value"].as_str().unwrap_or("");
        let mode = if matches!(
            requested,
            "renamed" | "restored" | "removed" | "small" | "strict"
        ) {
            requested
        } else {
            input["state"]["mode"].as_str().unwrap_or("restored")
        };
        let mut output = parse_json(&raw).unwrap();
        output["state"]["mode"] = json!(mode);
        output["view"]["inputBinding"] = json!(if mode == "strict" {
            "view"
        } else {
            "declaration"
        });
        match mode {
            "removed" => output["view"]["input"] = Value::Null,
            "renamed" => output["view"]["input"]["label"] = json!("Changed declaration"),
            "small" => output["view"]["input"]["maxBytes"] = json!(1),
            _ => {}
        }
        Ok(output.to_string())
    })
}

struct DeferredExtension {
    evaluate: Arc<Evaluation>,
    started: Receiver<Value>,
    release: SyncSender<()>,
    application_events: Arc<Mutex<Vec<Value>>>,
}

impl DeferredExtension {
    fn new() -> Self {
        let base = independent_evaluator();
        let (started_tx, started) = mpsc::channel();
        let (release, release_rx) = mpsc::sync_channel(1);
        let release_rx = Mutex::new(release_rx);
        let calls = AtomicUsize::new(0);
        let application_events = Arc::new(Mutex::new(vec![]));
        let observed = Arc::clone(&application_events);
        let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancellation, report| {
            let event = parse_json(input).unwrap()["event"].clone();
            if source.source == "application" {
                if !event.is_null() {
                    observed.lock().unwrap().push(event);
                }
            } else {
                started_tx.send(event).map_err(|_| "test_observer_closed")?;
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .map_err(|_| "test_gate_timeout")?;
                }
            }
            // The first extension deliberately succeeds after cancellation.
            // Its result still has to pass the engine's current authorization.
            base(source, input, cancellation, report)
        });
        Self {
            evaluate,
            started,
            release,
            application_events,
        }
    }
}

fn next_extension_result(engine: &mut Engine) -> Result<Commit, &'static str> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(result) = engine.poll_extension() {
            return result;
        }
        assert!(Instant::now() < deadline, "extension result did not arrive");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn application_reapproval_preserves_expired_state_and_requires_start_when_stopped() {
    let mut engine = engine(false);
    send(&mut engine, 1, "first subject input").unwrap();
    let peer_input = input(1, engine.revision(), "second subject input");
    engine.dispatch("subject:2", &peer_input).unwrap();
    let state = engine.state.clone();
    let view = engine.view.clone();
    let revision = engine.revision();
    let input_revision = engine.input_revision();
    let execution = engine.metrics().application_execution;

    // Shorten the real grant only after normal business has completed. Observe
    // actual expiry instead of assuming work fits into a short live window.
    engine
        .host
        .decide(
            "dev.test.application",
            Capability::AppHandle,
            Consent::Allow,
            Duration::from_millis(1),
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while engine.view().is_ok() {
        assert!(
            Instant::now() < deadline,
            "application grant did not expire"
        );
        thread::yield_now();
    }
    assert_eq!(engine.view().err(), Some("permission_denied"));
    assert_eq!(
        send(&mut engine, 2, "observed after expiry").err(),
        Some("permission_denied")
    );
    assert_eq!(engine.highest_request.as_ref(), [2, 1]);
    let expired = engine.host.status("dev.test.application").unwrap();
    assert_eq!(expired.state, ekdys_core::PluginState::Enabled);
    assert_eq!(engine.control("approve app"), Err("unknown_control"));
    assert_eq!(
        engine
            .host
            .status("dev.test.application")
            .unwrap()
            .generation,
        expired.generation
    );

    engine.approve_application(Capability::AppHandle).unwrap();
    let approved = engine.host.status("dev.test.application").unwrap();
    assert_eq!(approved.state, ekdys_core::PluginState::Enabled);
    assert_ne!(approved.generation, expired.generation);
    assert_eq!(engine.state, state);
    assert_eq!(engine.view, view);
    assert_eq!(engine.view().unwrap()["text"], "2");
    assert_eq!(
        (engine.revision(), engine.input_revision()),
        (revision, input_revision)
    );
    assert_eq!(engine.highest_request.as_ref(), [2, 1]);
    assert_eq!(engine.metrics().application_execution, execution);
    assert_eq!(
        send(&mut engine, 2, "retry rejected request").err(),
        Some("request_repeated")
    );
    send(&mut engine, 3, "fresh input after approval").unwrap();
    assert_eq!(engine.state["count"], 3);

    engine.control("stop app").unwrap();
    let stopped_revision = engine.revision();
    let stopped_input_revision = engine.input_revision();
    let stopped_execution = engine.metrics().application_execution;
    engine.approve_application(Capability::AppHandle).unwrap();
    assert_eq!(
        engine.host.status("dev.test.application").unwrap().state,
        ekdys_core::PluginState::Disabled
    );
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert_eq!(engine.view().err(), Some("plugin_disabled"));
    assert_eq!(
        (engine.revision(), engine.input_revision()),
        (stopped_revision, stopped_input_revision)
    );
    assert_eq!(engine.highest_request.as_ref(), [3, 1]);
    assert_eq!(engine.metrics().application_execution, stopped_execution);
    assert_eq!(
        send(&mut engine, 4, "approval did not start application").err(),
        Some("plugin_disabled")
    );
    engine.control("start app").unwrap();
    assert_eq!(engine.state["count"], 0);
    assert_eq!(engine.revision(), stopped_revision + 1);
    assert_eq!(engine.input_revision(), engine.revision());
    assert_eq!(
        send(&mut engine, 4, "retry while stopped").err(),
        Some("request_repeated")
    );
    send(&mut engine, 5, "new input after explicit start").unwrap();
    assert_eq!(engine.state["count"], 1);
    assert_eq!(engine.highest_request.as_ref(), [5, 1]);
}

#[test]
fn application_reapproval_cancels_old_deliveries_without_replacing_their_owner() {
    let deferred = DeferredExtension::new();
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        Arc::clone(&deferred.evaluate),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "inflight before explicit approval").unwrap();
    deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    send(&mut engine, 2, "queued before explicit approval").unwrap();
    assert_eq!(engine.queue.len(), 1);
    let owner = engine.inflight.as_ref().unwrap();
    let owner_id = owner.thread.thread().id();
    let cancellation = owner.cancellation.clone();
    assert!(!cancellation.is_cancelled());
    let state = engine.state.clone();
    let view = engine.view.clone();
    let revision = engine.revision();
    let input_revision = engine.input_revision();
    let execution = engine.metrics().application_execution;
    let extension_status = engine.host.status("dev.test.extension").unwrap();
    assert_management_status(&engine, "enabled", None, Some(("enabled", None)));

    engine.approve_application(Capability::AppHandle).unwrap();
    assert!(cancellation.is_cancelled());
    assert!(engine.queue.is_empty());
    let owner = engine.inflight.as_ref().unwrap();
    assert_eq!(owner.thread.thread().id(), owner_id);
    assert_eq!(
        engine.host.validate_call(
            "dev.test.application",
            &owner.delivery.app_ticket,
            Capability::AppHandle,
        ),
        Err(ekdys_core::HostError::StaleTicket)
    );
    assert_eq!(engine.check_delivery(&owner.delivery.tickets), Ok(()));
    assert_eq!(engine.state, state);
    assert_eq!(engine.view, view);
    assert_eq!(
        (engine.revision(), engine.input_revision()),
        (revision, input_revision)
    );
    assert_eq!(engine.highest_request.as_ref(), [2, 0]);
    assert_eq!(engine.metrics().application_execution, execution);
    let unchanged = engine.host.status("dev.test.extension").unwrap();
    assert_eq!(unchanged.state, extension_status.state);
    assert_eq!(unchanged.generation, extension_status.generation);
    assert_management_status(&engine, "enabled", None, Some(("enabled", None)));
    assert!(engine.poll_extension().is_none());
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));

    // This evaluator deliberately ignores cancellation and returns a valid
    // late invocation. The original owner must join it and reject its ticket.
    deferred.release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !engine.inflight.as_ref().unwrap().thread.is_finished() {
        assert!(
            Instant::now() < deadline,
            "cancelled extension did not finish"
        );
        thread::yield_now();
    }
    // A completed but unpolled owner still belongs to Engine. A status query
    // must leave it and its original stale ticket for the normal poll to join.
    assert_management_status(&engine, "enabled", None, Some(("enabled", None)));
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("stale_ticket")
    );
    assert!(engine.inflight.is_none());
    assert!(engine.queue.is_empty());
    assert_eq!(engine.state, state);
    assert_eq!(engine.view, view);
    assert_eq!(engine.revision(), revision);
    assert_eq!(engine.metrics().application_execution, execution);
    // The invalid queued event and the joined old invocation each fail once.
    assert_eq!(engine.metrics().extension_failed, 2);
    assert_eq!(engine.metrics().extension_committed, 0);
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));

    send(&mut engine, 3, "fresh event under the approved generation").unwrap();
    let fresh = deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    assert_eq!(fresh["payload"]["count"], 3);
    next_extension_result(&mut engine).unwrap();
    assert_eq!(engine.state["count"], 4);
    assert_eq!(engine.revision(), revision + 2);
    assert_eq!(engine.highest_request.as_ref(), [3, 0]);
    assert_eq!(engine.metrics().extension_failed, 2);
    assert_eq!(engine.metrics().extension_committed, 1);

    engine.control("revoke read").unwrap();
    engine.approve_application(Capability::AppHandle).unwrap();
    assert_eq!(engine.control("start extension"), Err("permission_denied"));
    send(
        &mut engine,
        4,
        "application approval does not regrant extension",
    )
    .unwrap();
    assert_eq!(engine.state["count"], 5);
    assert!(engine.inflight.is_none());
    assert!(engine.queue.is_empty());
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(engine.shutdown_extension(), Ok(()));
}

#[test]
fn extension_approval_rejects_invalid_targets_before_canceling_and_reclaims_old_deliveries() {
    let mut application_only = engine(false);
    send(
        &mut application_only,
        1,
        "application without an installed extension",
    )
    .unwrap();
    for capability in EXTENSION_CAPS.into_iter().chain([Capability::AppHandle]) {
        assert_eq!(
            application_only.approve_extension(capability),
            Err("extension_unavailable")
        );
    }
    assert_eq!(application_only.state["count"], 1);
    assert_eq!(application_only.revision(), 2);
    assert_eq!(application_only.highest_request.as_ref(), [1, 0]);

    for (capability, command) in EXTENSION_CAPS.into_iter().zip([
        "approve extension subscribe",
        "approve extension read",
        "approve extension invoke",
    ]) {
        let deferred = DeferredExtension::new();
        let mut engine = crate::test_support::engine(
            application(),
            Some(extension()),
            Duration::from_secs(900),
            Arc::clone(&deferred.evaluate),
            crate::test_support::subject_ids(),
        )
        .unwrap();
        let app_ticket = engine
            .host
            .begin_call("dev.test.application", Capability::AppHandle)
            .unwrap();
        send(&mut engine, 1, "inflight before extension approval").unwrap();
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        send(&mut engine, 2, "queued before extension approval").unwrap();
        let state = engine.state.clone();
        let view = engine.view.clone();
        let revisions = (engine.revision(), engine.input_revision());
        let execution = engine.metrics().application_execution;
        let generation = engine.host.status("dev.test.extension").unwrap().generation;
        let owner = engine.inflight.as_ref().unwrap();
        let owner_id = owner.thread.thread().id();
        let cancellation = owner.cancellation.clone();
        assert_eq!(engine.queue.len(), 1);
        assert!(!cancellation.is_cancelled());

        assert_eq!(engine.control(command), Err("unknown_control"));
        assert_eq!(
            engine.approve_extension(Capability::AppHandle),
            Err("capability_undeclared")
        );
        assert_eq!(
            engine.host.status("dev.test.extension").unwrap().generation,
            generation
        );
        assert_eq!(engine.queue.len(), 1);
        assert!(!cancellation.is_cancelled());
        assert_eq!(
            engine.inflight.as_ref().unwrap().thread.thread().id(),
            owner_id
        );
        assert_eq!(
            engine.check_delivery(&engine.inflight.as_ref().unwrap().delivery.tickets),
            Ok(())
        );

        engine.approve_extension(capability).unwrap();
        assert!(engine.queue.is_empty());
        assert!(cancellation.is_cancelled());
        let status = engine.host.status("dev.test.extension").unwrap();
        assert_eq!(status.state, ekdys_core::PluginState::Enabled);
        assert_ne!(status.generation, generation);
        let owner = engine.inflight.as_ref().unwrap();
        assert_eq!(owner.thread.thread().id(), owner_id);
        for (ticket, capability) in owner.delivery.tickets.iter().zip(EXTENSION_CAPS) {
            assert_eq!(
                engine
                    .host
                    .validate_call("dev.test.extension", ticket, capability),
                Err(ekdys_core::HostError::StaleTicket)
            );
        }
        assert_eq!(
            engine
                .host
                .validate_call("dev.test.application", &app_ticket, Capability::AppHandle),
            Ok(())
        );
        assert_eq!(engine.state, state);
        assert_eq!(engine.view, view);
        assert_eq!((engine.revision(), engine.input_revision()), revisions);
        assert_eq!(engine.highest_request.as_ref(), [2, 0]);
        assert_eq!(engine.metrics().application_execution, execution);
        assert!(engine.poll_extension().is_none());
        assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));

        deferred.release.send(()).unwrap();
        assert_eq!(
            next_extension_result(&mut engine).err(),
            Some("stale_ticket")
        );
        assert!(engine.inflight.is_none());
        assert!(engine.queue.is_empty());
        assert_eq!(engine.state, state);
        assert_eq!(engine.view, view);
        assert_eq!((engine.revision(), engine.input_revision()), revisions);
        assert_eq!(engine.metrics().application_execution, execution);
        assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));
        send(&mut engine, 3, "new delivery after old owner was joined").unwrap();
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        next_extension_result(&mut engine).unwrap();
        assert_eq!(engine.state["count"], 4);
        assert_eq!(engine.revision(), revisions.0 + 2);
        assert_eq!(engine.highest_request.as_ref(), [3, 0]);
        assert_eq!(engine.metrics().extension_failed, 1);
        assert_eq!(engine.metrics().extension_committed, 1);
        assert_eq!(engine.shutdown_extension(), Ok(()));
    }
}

#[test]
fn extension_approval_restores_only_selected_revoked_permissions_and_keeps_start_explicit() {
    let mut engine = engine(true);
    send(
        &mut engine,
        1,
        "normal extension response before revocation",
    )
    .unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    assert_eq!(engine.state["count"], 2);
    for command in ["revoke subscribe", "revoke read", "revoke invoke"] {
        engine.control(command).unwrap();
    }
    engine.control("stop app").unwrap();
    let app_generation = engine
        .host
        .status("dev.test.application")
        .unwrap()
        .generation;
    let stopped_revision = engine.revision();
    let stopped_input_revision = engine.input_revision();
    let stopped_execution = engine.metrics().application_execution;

    engine
        .approve_extension(Capability::EventSubscribe)
        .unwrap();
    assert_eq!(engine.control("start extension"), Err("plugin_disabled"));
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert_eq!(
        (engine.revision(), engine.input_revision()),
        (stopped_revision, stopped_input_revision)
    );
    assert_eq!(engine.highest_request.as_ref(), [1, 0]);
    assert_eq!(engine.metrics().application_execution, stopped_execution);
    assert_eq!(
        engine
            .host
            .status("dev.test.application")
            .unwrap()
            .generation,
        app_generation
    );
    assert_eq!(
        engine.host.status("dev.test.extension").unwrap().state,
        ekdys_core::PluginState::Disabled
    );

    engine.control("start app").unwrap();
    assert_eq!(engine.state["count"], 0);
    assert_eq!(engine.control("start extension"), Err("permission_denied"));
    let state = engine.state.clone();
    let view = engine.view.clone();
    let revisions = (engine.revision(), engine.input_revision());
    let execution = engine.metrics().application_execution;
    let app_ticket = engine
        .host
        .begin_call("dev.test.application", Capability::AppHandle)
        .unwrap();
    for (capability, remaining_missing) in [
        (Capability::EventRead, true),
        (Capability::AppInvoke, false),
    ] {
        engine.approve_extension(capability).unwrap();
        assert_eq!(engine.state, state);
        assert_eq!(engine.view, view);
        assert_eq!((engine.revision(), engine.input_revision()), revisions);
        assert_eq!(engine.highest_request.as_ref(), [1, 0]);
        assert_eq!(engine.metrics().application_execution, execution);
        assert_eq!(
            engine
                .host
                .validate_call("dev.test.application", &app_ticket, Capability::AppHandle),
            Ok(())
        );
        assert_eq!(
            engine.host.status("dev.test.extension").unwrap().state,
            ekdys_core::PluginState::Disabled
        );
        assert!(engine.inflight.is_none());
        assert!(engine.queue.is_empty());
        if remaining_missing {
            assert_eq!(engine.control("start extension"), Err("permission_denied"));
        }
    }
    send(&mut engine, 2, "fully approved extension is still stopped").unwrap();
    assert_eq!(engine.state["count"], 1);
    assert!(engine.inflight.is_none());
    assert!(engine.queue.is_empty());
    engine.control("start extension").unwrap();
    send(&mut engine, 3, "new delivery after explicit start").unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    assert_eq!(engine.state["count"], 3);
    assert_eq!(engine.highest_request.as_ref(), [3, 0]);
    assert_eq!(engine.metrics().extension_committed, 2);
    assert_eq!(engine.metrics().extension_failed, 0);
}

#[test]
fn extension_approval_preserves_other_expired_permissions_and_resumes_enabled_delivery() {
    let original = extension();
    let mut manifest = serde_json::to_value(original.manifest()).unwrap();
    for permission in manifest["permissions"].as_array_mut().unwrap() {
        permission["required"] = json!(false);
    }
    let optional_extension = admitted_package(&manifest.to_string(), original.source());
    let mut engine = crate::test_support::engine(
        application(),
        Some(optional_extension),
        Duration::from_secs(900),
        evaluator(),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "normal event before expiry").unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    assert_eq!(engine.state["count"], 2);
    let app_ticket = engine
        .host
        .begin_call("dev.test.application", Capability::AppHandle)
        .unwrap();

    // Optional declarations let each actual capability's expiry be observed
    // independently, without another required grant masking its own result.
    for capability in EXTENSION_CAPS {
        engine
            .host
            .decide(
                "dev.test.extension",
                capability,
                Consent::Allow,
                Duration::from_millis(1),
            )
            .unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let expired = EXTENSION_CAPS.into_iter().all(|capability| {
            match engine.host.begin_call("dev.test.extension", capability) {
                Err(ekdys_core::HostError::PermissionDenied) => true,
                Ok(_) => false,
                Err(error) => panic!("unexpected expiry error: {error}"),
            }
        });
        if expired {
            break;
        }
        assert!(Instant::now() < deadline, "extension grants did not expire");
        thread::yield_now();
    }
    assert_eq!(
        engine.host.status("dev.test.extension").unwrap().state,
        ekdys_core::PluginState::Enabled
    );
    assert_eq!(
        engine.control("start extension"),
        Err("extension_already_running")
    );
    send(
        &mut engine,
        2,
        "accepted app event while extension is expired",
    )
    .unwrap();
    assert!(engine.inflight.is_none());
    assert!(engine.queue.is_empty());

    for (index, capability) in EXTENSION_CAPS.into_iter().enumerate() {
        let state = engine.state.clone();
        let view = engine.view.clone();
        let revisions = (engine.revision(), engine.input_revision());
        let execution = engine.metrics().application_execution;
        let floor = engine.highest_request.clone();
        engine.approve_extension(capability).unwrap();
        assert_eq!(engine.state, state);
        assert_eq!(engine.view, view);
        assert_eq!((engine.revision(), engine.input_revision()), revisions);
        assert_eq!(engine.highest_request, floor);
        assert_eq!(engine.metrics().application_execution, execution);
        assert_eq!(
            engine
                .host
                .validate_call("dev.test.application", &app_ticket, Capability::AppHandle),
            Ok(())
        );
        assert_eq!(
            engine.host.status("dev.test.extension").unwrap().state,
            ekdys_core::PluginState::Enabled
        );
        assert!(engine.inflight.is_none());
        assert!(engine.queue.is_empty());
        for (position, candidate) in EXTENSION_CAPS.into_iter().enumerate() {
            let result = engine.host.begin_call("dev.test.extension", candidate);
            if position <= index {
                assert!(result.is_ok());
            } else {
                assert_eq!(result.err(), Some(ekdys_core::HostError::PermissionDenied));
            }
        }
        send(
            &mut engine,
            index as u64 + 3,
            "new event after one capability decision",
        )
        .unwrap();
        if index + 1 < EXTENSION_CAPS.len() {
            assert!(engine.inflight.is_none());
            assert!(engine.queue.is_empty());
            assert_eq!(engine.metrics().extension_committed, 1);
        } else {
            assert!(drain(&mut engine)[0].is_ok());
        }
    }
    assert_eq!(engine.state["count"], 7);
    assert_eq!(engine.highest_request.as_ref(), [5, 0]);
    assert_eq!(engine.metrics().extension_committed, 2);
    assert_eq!(engine.metrics().extension_failed, 0);
    assert_eq!(
        engine.control("start extension"),
        Err("extension_already_running")
    );
}

#[test]
fn event_ids_follow_commits_across_rejection_and_application_restart() {
    let deferred = DeferredExtension::new();
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        Arc::clone(&deferred.evaluate),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    assert_eq!(engine.revision(), 1);

    for (request, expected_revision) in [(1, 2), (3, 4), (4, 7)] {
        let committed = send(&mut engine, request, "explicit application input").unwrap();
        assert_eq!(committed.revision, expected_revision);
        let delivery = deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert_eq!(delivery["id"], committed.revision);
        assert_eq!(delivery["causation"], Value::Null);
        if request == 1 {
            deferred.release.send(()).unwrap();
        }
        let reply = next_extension_result(&mut engine).unwrap();
        assert_eq!(reply.revision, committed.revision + 1);
        assert!(engine.inflight.is_none());
        assert!(engine.queue.is_empty());

        if request == 1 {
            let state = engine.state.clone();
            let view = engine.view().unwrap().clone();
            let revisions = (engine.revision(), engine.input_revision());
            assert_eq!(
                send(&mut engine, 2, "invalid-output").err(),
                Some("invalid_application_output")
            );
            assert_eq!(engine.state, state);
            assert_eq!(engine.view().unwrap(), &view);
            assert_eq!((engine.revision(), engine.input_revision()), revisions);
            assert_eq!(engine.request_floor("subject:1"), Ok(2));
            assert_eq!(
                send(&mut engine, 2, "cannot retry a spent request").err(),
                Some("request_repeated")
            );
            assert!(engine.inflight.is_none());
            assert!(engine.queue.is_empty());
            assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));
        } else if request == 3 {
            engine.control("stop app").unwrap();
            assert!(engine.state.is_null());
            assert_eq!(engine.view().err(), Some("plugin_disabled"));
            engine.control("start app").unwrap();
            assert_eq!(engine.revision(), 6);
            assert_eq!(engine.input_revision(), 6);
            assert_eq!(engine.state["count"], 0);
            assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));
        }
    }

    // A rejected evaluation spends its request number but not commit 4;
    // restart initialization commits revision 6 without a non-null event.
    let events = deferred.application_events.lock().unwrap();
    let identities = events
        .iter()
        .map(|event| {
            (
                event["id"].as_u64().unwrap(),
                event["kind"].as_str().unwrap(),
                event["causation"].as_u64(),
                event["depth"].as_u64().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        identities,
        [
            (2, "input", None, 0),
            (3, "invoke", Some(2), 1),
            (4, "input", None, 0),
            (4, "input", None, 0),
            (5, "invoke", Some(4), 1),
            (7, "input", None, 0),
            (8, "invoke", Some(7), 1),
        ]
    );
    drop(events);
    assert_eq!(engine.request_floor("subject:1"), Ok(4));
    assert_eq!(engine.metrics().accepted, 3);
    assert_eq!(engine.metrics().extension_committed, 3);
    assert_eq!(engine.metrics().extension_failed, 0);
    assert_eq!(engine.shutdown_extension(), Ok(()));
    assert!(engine.inflight.is_none());
    assert!(engine.queue.is_empty());
}

#[test]
fn event_ids_reach_the_final_revision_before_exhaustion_and_new_engine_recovery() {
    let deferred = DeferredExtension::new();
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        Arc::clone(&deferred.evaluate),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "normal input before the finite boundary").unwrap();
    deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    deferred.release.send(()).unwrap();
    next_extension_result(&mut engine).unwrap();

    // Seed the finite boundary after a normal input and extension round trip.
    engine.revision = MAX_INTEGER - 2;
    let final_input = send(&mut engine, 2, "last input with room for its extension").unwrap();
    assert_eq!(final_input.revision, MAX_INTEGER - 1);
    let delivery = deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let final_extension = next_extension_result(&mut engine);
    let final_revision = engine.revision();
    let last_event = deferred
        .application_events
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    let state = engine.state.clone();
    let view = engine.view().unwrap().clone();
    let token = engine.input_revision();
    let calls = deferred.application_events.lock().unwrap().len();
    let rejected = send(&mut engine, 3, "no further commit can be allocated");
    let unchanged = engine.state == state
        && engine.view().unwrap() == &view
        && engine.revision() == final_revision
        && engine.input_revision() == token
        && deferred.application_events.lock().unwrap().len() == calls;
    let floor = engine.request_floor("subject:1");
    let repeated = send(&mut engine, 3, "cannot retry an exhausted request");
    let shutdown = engine.shutdown_extension();
    let released = engine.inflight.is_none() && engine.queue.is_empty();
    drop(engine);

    // Complete resource cleanup and a fresh legal journey before asserting the
    // final boundary, so a failed expectation cannot strand a worker.
    let mut recovered = self::engine(true);
    let recovered_input = send(&mut recovered, 1, "explicit input in a new engine").unwrap();
    let recovered_results = drain(&mut recovered);
    let recovered_state = recovered.state["count"].clone();
    let recovered_shutdown = recovered.shutdown_extension();
    let recovered_released = recovered.inflight.is_none() && recovered.queue.is_empty();

    assert_eq!(
        final_extension.as_ref().map(|commit| commit.revision),
        Ok(MAX_INTEGER)
    );
    assert_eq!(final_revision, MAX_INTEGER);
    assert_eq!(delivery["id"], MAX_INTEGER - 1);
    assert_eq!(last_event["id"], MAX_INTEGER);
    assert_eq!(last_event["kind"], "invoke");
    assert_eq!(last_event["causation"], delivery["id"]);
    assert_eq!(rejected.err(), Some("revision_exhausted"));
    assert!(unchanged);
    assert_eq!(floor, Ok(3));
    assert_eq!(repeated.err(), Some("request_repeated"));
    assert_eq!(shutdown, Ok(()));
    assert!(released);
    assert_eq!(recovered_input.revision, 2);
    assert_eq!(recovered_results.len(), 1);
    assert_eq!(
        recovered_results[0].as_ref().map(|commit| commit.revision),
        Ok(3)
    );
    assert_eq!(recovered_state, 2);
    assert_eq!(recovered_shutdown, Ok(()));
    assert!(recovered_released);
}

#[test]
fn extension_activation_requires_a_running_application_and_preserves_pending_ownership() {
    let deferred = DeferredExtension::new();
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        Arc::clone(&deferred.evaluate),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "normal response").unwrap();
    deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    deferred.release.send(()).unwrap();
    next_extension_result(&mut engine).unwrap();
    assert_eq!(engine.state["count"], 2);
    assert_eq!(engine.metrics().extension_committed, 1);

    send(&mut engine, 2, "inflight before shutdown").unwrap();
    deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    send(&mut engine, 3, "queued before shutdown").unwrap();
    assert_eq!(engine.queue.len(), 1);
    let worker = engine.inflight.as_ref().unwrap().thread.thread().id();
    engine.control("stop app").unwrap();
    assert!(engine.queue.is_empty());
    assert_eq!(
        engine.control("start extension"),
        Err("extension_already_running")
    );
    engine.control("stop extension").unwrap();
    let status = engine.host.status("dev.test.extension").unwrap();
    assert_eq!(status.state, ekdys_core::PluginState::Disabled);
    let revision = engine.revision();
    let token = engine.input_revision();
    let evaluations = deferred.application_events.lock().unwrap().len();
    for _ in 0..2 {
        assert_eq!(engine.control("start extension"), Err("plugin_disabled"));
        let unchanged = engine.host.status("dev.test.extension").unwrap();
        assert_eq!(unchanged.state, status.state);
        assert_eq!(unchanged.generation, status.generation);
        assert_eq!(
            (engine.revision(), engine.input_revision()),
            (revision, token)
        );
        assert!(engine.state.is_null());
        assert!(engine.view.is_none());
        assert!(engine.queue.is_empty());
        assert_eq!(
            engine.inflight.as_ref().unwrap().thread.thread().id(),
            worker
        );
        assert_eq!(
            deferred.application_events.lock().unwrap().len(),
            evaluations
        );
        assert_eq!(engine.metrics().extension_failed, 0);
        assert_eq!(engine.metrics().extension_committed, 1);
        assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));
    }

    engine.control("start app").unwrap();
    let unchanged = engine.host.status("dev.test.extension").unwrap();
    assert_eq!(unchanged.state, ekdys_core::PluginState::Disabled);
    assert_eq!(unchanged.generation, status.generation);
    send(&mut engine, 4, "application without an active extension").unwrap();
    assert_eq!(engine.state["count"], 1);
    assert!(engine.queue.is_empty());
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));
    engine.control("start extension").unwrap();
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("stale_ticket")
    );
    assert_eq!(engine.state["count"], 1);
    assert_eq!(engine.metrics().extension_failed, 1);
    assert_eq!(engine.metrics().extension_inflight, 0);
    send(&mut engine, 5, "new response after explicit start").unwrap();
    next_extension_result(&mut engine).unwrap();
    assert_eq!(engine.state["count"], 3);
    assert_eq!(engine.metrics().extension_committed, 2);
    assert_eq!(engine.metrics().extension_failed, 1);
    assert!(engine.queue.is_empty());

    engine.control("stop extension").unwrap();
    send(&mut engine, 6, "removed").unwrap();
    assert!(engine.view().unwrap()["input"].is_null());
    assert_eq!(
        engine.host.status("dev.test.extension").unwrap().state,
        ekdys_core::PluginState::Disabled
    );
    engine.control("start extension").unwrap();
    assert_eq!(
        engine.host.status("dev.test.extension").unwrap().state,
        ekdys_core::PluginState::Enabled
    );
    assert!(engine.queue.is_empty());
    assert!(engine.inflight.is_none());

    let mut application_only = self::engine(false);
    application_only.control("stop app").unwrap();
    assert_eq!(
        application_only.control("start extension"),
        Err("extension_unavailable")
    );
}

#[test]
fn extension_activation_requires_initialized_view_after_application_reauthorization() {
    let mut engine = engine(true);
    send(&mut engine, 1, "normal response").unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    assert_eq!(engine.state["count"], 2);
    engine.control("stop app").unwrap();
    engine.control("stop extension").unwrap();
    engine
        .host
        .decide(
            "dev.test.application",
            Capability::AppHandle,
            Consent::Deny,
            Duration::ZERO,
        )
        .unwrap();
    let status = engine.host.status("dev.test.extension").unwrap();
    let revision = engine.revision();
    let token = engine.input_revision();
    assert_eq!(engine.view().err(), Some("plugin_disabled"));
    assert_eq!(
        engine.host.status("dev.test.extension").unwrap().generation,
        status.generation
    );
    engine
        .host
        .decide(
            "dev.test.application",
            Capability::AppHandle,
            Consent::Allow,
            Duration::from_secs(900),
        )
        .unwrap();
    // A valid Host grant and enabled plugin do not initialize application state.
    engine.host.enable("dev.test.application").unwrap();
    assert_eq!(engine.view().err(), Some("application_unavailable"));
    for _ in 0..2 {
        assert_eq!(
            engine.control("start extension"),
            Err("application_unavailable")
        );
        let unchanged = engine.host.status("dev.test.extension").unwrap();
        assert_eq!(unchanged.state, ekdys_core::PluginState::Disabled);
        assert_eq!(unchanged.generation, status.generation);
        assert_eq!(
            (engine.revision(), engine.input_revision()),
            (revision, token)
        );
        assert!(engine.state.is_null());
        assert!(engine.view.is_none());
        assert!(engine.queue.is_empty());
        assert!(engine.inflight.is_none());
        assert_eq!(engine.metrics().extension_failed, 0);
        assert_eq!(engine.metrics().extension_committed, 1);
    }
    engine.control("start app").unwrap();
    assert_eq!(
        engine.host.status("dev.test.extension").unwrap().state,
        ekdys_core::PluginState::Disabled
    );
    engine.control("start extension").unwrap();
    send(&mut engine, 2, "fresh initialized application").unwrap();
    assert!(drain(&mut engine)[0].is_ok());
    assert_eq!(engine.state["count"], 2);
    assert_eq!(engine.metrics().extension_committed, 2);
    assert_eq!(engine.metrics().extension_failed, 0);
}

#[test]
fn extension_input_preconditions_reject_changed_declarations_and_recover() {
    for (changes, current_error) in [
        (vec!["renamed"], None),
        (vec!["small"], Some("input_too_large_or_invalid")),
        (vec!["strict"], None),
        (vec!["removed"], Some("input_unavailable")),
        (vec!["renamed", "restored"], None),
    ] {
        let deferred = DeferredExtension::new();
        let mut engine = crate::test_support::engine(
            application(),
            Some(extension()),
            Duration::from_secs(900),
            Arc::clone(&deferred.evaluate),
            crate::test_support::subject_ids(),
        )
        .unwrap();
        send(&mut engine, 1, "normal invocation").unwrap();
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        deferred.release.send(()).unwrap();
        next_extension_result(&mut engine).unwrap();
        assert_eq!(engine.state["count"], 2);
        assert_eq!(engine.metrics().extension_committed, 1);

        let original_declaration = engine.view().unwrap()["input"].clone();
        let original_token = engine.input_revision();
        send(&mut engine, 2, "inflight before change").unwrap();
        let inflight = deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        send(&mut engine, 3, "queued before change").unwrap();
        assert_eq!(engine.queue.len(), 1);
        for (index, change) in changes.iter().enumerate() {
            send(&mut engine, index as u64 + 4, change).unwrap();
        }
        assert_ne!(engine.input_revision(), original_token);
        if changes.last() == Some(&"restored") {
            assert_eq!(engine.view().unwrap()["input"], original_declaration);
        }
        let revision = engine.revision();
        let token = engine.input_revision();
        let state = engine.state.clone();
        let view = engine.view().unwrap().clone();
        let application_calls = deferred.application_events.lock().unwrap().len();
        for failure in 1..=2 {
            assert_eq!(
                next_extension_result(&mut engine).err(),
                Some("stale_revision"),
                "old invocation survived declaration changes {changes:?}"
            );
            assert_eq!(
                (engine.revision(), engine.input_revision()),
                (revision, token)
            );
            assert_eq!(engine.state, state);
            assert_eq!(engine.view().unwrap(), &view);
            assert_eq!(
                deferred.application_events.lock().unwrap().len(),
                application_calls
            );
            assert_eq!(engine.metrics().extension_failed, failure);
            assert_eq!(engine.metrics().extension_committed, 1);
        }
        let queued = deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert_ne!(queued["id"], inflight["id"]);
        assert_eq!(queued["payload"]["count"], 4);
        let remaining = drain(&mut engine);
        assert_eq!(remaining.len(), changes.len());
        for (index, result) in remaining.iter().enumerate() {
            let expected = if index + 1 < changes.len() {
                Some("stale_revision")
            } else {
                current_error
            };
            assert_eq!(result.as_ref().err().copied(), expected);
        }
        assert!(engine.queue.is_empty());
        assert_eq!(engine.metrics().extension_inflight, 0);

        engine.control("stop app").unwrap();
        engine.control("start app").unwrap();
        let failures = engine.metrics().extension_failed;
        let committed = engine.metrics().extension_committed;
        send(&mut engine, 10, "fresh declaration after restart").unwrap();
        next_extension_result(&mut engine).unwrap();
        assert_eq!(engine.state["count"], 2);
        assert_eq!(engine.metrics().extension_failed, failures);
        assert_eq!(engine.metrics().extension_committed, committed + 1);
    }
}

#[test]
fn extension_input_preconditions_respect_strict_and_independent_display_revisions() {
    for strict in [true, false] {
        let deferred = DeferredExtension::new();
        let mut engine = crate::test_support::engine(
            application(),
            Some(extension()),
            Duration::from_secs(900),
            Arc::clone(&deferred.evaluate),
            crate::test_support::subject_ids(),
        )
        .unwrap();
        send(&mut engine, 1, if strict { "strict" } else { "restored" }).unwrap();
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        deferred.release.send(()).unwrap();
        next_extension_result(&mut engine).unwrap();
        let token = engine.input_revision();
        let declaration = engine.view().unwrap()["input"].clone();
        send(&mut engine, 2, "pending response").unwrap();
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        send(&mut engine, 3, "parallel display update").unwrap();
        assert_eq!(engine.input_revision(), token);
        assert_eq!(engine.view().unwrap()["input"], declaration);
        assert_eq!(engine.state["count"], 4);
        let revision = engine.revision();
        assert_eq!(
            next_extension_result(&mut engine).err(),
            strict.then_some("stale_revision")
        );
        assert_eq!(engine.revision(), revision + u64::from(!strict));
        assert_eq!(engine.state["count"], 4 + u64::from(!strict));
        next_extension_result(&mut engine).unwrap();
        assert_eq!(engine.state["count"], if strict { 5 } else { 6 });
        assert_eq!(engine.metrics().extension_failed, u64::from(strict));
        assert_eq!(
            engine.metrics().extension_committed,
            if strict { 2 } else { 3 }
        );
        assert_eq!(engine.input_revision(), token);
        assert!(engine.queue.is_empty());
        send(&mut engine, 4, "fresh response").unwrap();
        next_extension_result(&mut engine).unwrap();
        assert_eq!(engine.state["count"], if strict { 7 } else { 8 });
        assert_eq!(engine.metrics().extension_failed, u64::from(strict));
    }
}

#[test]
fn extension_input_preconditions_do_not_discard_null_notifications_or_bypass_authorization() {
    for command in ["revoke read", "stop app"] {
        let deferred = DeferredExtension::new();
        let base = Arc::clone(&deferred.evaluate);
        let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancellation, report| {
            let output = base(source, input, cancellation, report)?;
            Ok(if source.source == "application" {
                output
            } else {
                json!({"eventVersion":1,"invocation":null}).to_string()
            })
        });
        let mut engine = crate::test_support::engine(
            application(),
            Some(extension()),
            Duration::from_secs(900),
            evaluate,
            crate::test_support::subject_ids(),
        )
        .unwrap();
        send(&mut engine, 1, "normal notification").unwrap();
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        deferred.release.send(()).unwrap();
        assert!(drain(&mut engine).is_empty());
        let token = engine.input_revision();
        send(&mut engine, 2, "inflight notification").unwrap();
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        send(&mut engine, 3, "queued notification").unwrap();
        send(&mut engine, 4, "renamed").unwrap();
        send(&mut engine, 5, "restored").unwrap();
        assert_ne!(engine.input_revision(), token);
        let revision = engine.revision();
        assert!(drain(&mut engine).is_empty());
        for count in 3..=5 {
            let notification = deferred
                .started
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
            assert_eq!(notification["payload"]["count"], count);
        }
        assert_eq!(engine.revision(), revision);
        assert_eq!(engine.state["count"], 5);
        assert_eq!(engine.metrics().extension_committed, 0);
        assert_eq!(engine.metrics().extension_failed, 0);
        assert_eq!(engine.metrics().extension_inflight, 0);

        send(&mut engine, 6, "notification before revocation").unwrap();
        deferred
            .started
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        engine.control(command).unwrap();
        let revision = engine.revision();
        let state = engine.state.clone();
        assert_eq!(
            next_extension_result(&mut engine).err(),
            Some("stale_ticket")
        );
        assert_eq!(engine.revision(), revision);
        assert_eq!(engine.state, state);
        assert_eq!(engine.metrics().extension_failed, 1);
        assert_eq!(engine.metrics().extension_committed, 0);
        if command == "stop app" {
            engine.control("start app").unwrap();
        } else {
            engine
                .host
                .decide(
                    "dev.test.extension",
                    Capability::EventRead,
                    Consent::Allow,
                    Duration::from_secs(900),
                )
                .unwrap();
        }
        send(&mut engine, 7, "fresh authorized notification").unwrap();
        assert!(drain(&mut engine).is_empty());
        assert_eq!(
            engine.state["count"],
            if command == "stop app" { 1 } else { 7 }
        );
        assert_eq!(engine.metrics().extension_failed, 1);
        assert_eq!(engine.metrics().extension_committed, 0);
        assert_eq!(engine.metrics().extension_inflight, 0);
    }
}

#[test]
fn independent_input_accepts_two_subjects_and_extension_without_retry() {
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        independent_evaluator(),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let original_revision = engine.revision();
    let token = engine.input_revision();
    for (subject, id) in [("subject:1", 1), ("subject:2", 1), ("subject:1", 2)] {
        assert!(
            engine
                .dispatch(subject, &input(id, original_revision, "append"))
                .is_ok()
        );
    }
    let replies = drain(&mut engine);
    assert_eq!(replies.len(), 3);
    assert!(replies.iter().all(Result::is_ok));
    assert_eq!(engine.state["count"], 6);
    assert_eq!(engine.revision(), 7);
    assert_eq!(engine.input_revision(), token);
    assert_eq!(engine.metrics().accepted, 3);
    assert_eq!(
        engine
            .dispatch("subject:1", &input(2, 1, "duplicate"))
            .err(),
        Some("request_repeated")
    );

    // An application can restore strict view preconditions; the old token and
    // old presentation revision must not become valid under the new mode.
    send(&mut engine, 3, "strict").unwrap();
    let strict_revision = engine.revision();
    let mut old_view = parse_json(&input(4, original_revision, "stale")).unwrap();
    old_view["inputRevision"] = json!(engine.input_revision());
    assert_eq!(
        engine.dispatch("subject:1", &old_view.to_string()).err(),
        Some("stale_revision")
    );
    assert_eq!(engine.revision(), strict_revision);
}

#[test]
fn connected_inputs_survive_extension_restart_and_reject_the_old_result() {
    let deferred = DeferredExtension::new();
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        Arc::clone(&deferred.evaluate),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let original_revision = engine.revision();
    let token = engine.input_revision();
    let old_connection = AtomicBool::new(false);
    let peer_connection = AtomicBool::new(false);
    let expires = Instant::now() + Duration::from_secs(30);

    engine
        .dispatch_connected(
            "subject:1",
            &input(1, original_revision, "first input"),
            &RequestControl::new(
                &old_connection,
                expires,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            ),
        )
        .unwrap();
    let first_delivery = deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    assert_eq!(first_delivery["source"], "dev.test.application");
    assert_eq!(first_delivery["actor"], "subject:1");
    assert_eq!(first_delivery["causation"], Value::Null);
    assert_eq!(first_delivery["payload"]["count"], 1);
    engine
        .dispatch_connected(
            "subject:2",
            &input(1, original_revision, "second input"),
            &RequestControl::new(
                &peer_connection,
                expires,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            ),
        )
        .unwrap();
    assert_eq!(engine.view().unwrap()["text"], "2");
    assert_eq!(engine.input_revision(), token);
    assert_eq!(engine.metrics().extension_inflight, 1);
    assert_eq!(engine.queue.len(), 1);
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));

    let before_restart = engine.revision();
    engine.control("stop extension").unwrap();
    engine.control("start extension").unwrap();
    assert!(engine.queue.is_empty());
    assert_eq!(engine.revision(), before_restart);
    old_connection.store(true, Ordering::Release);
    let next_request = engine.request_floor("subject:1").unwrap() + 1;
    assert_eq!(
        engine
            .dispatch_connected(
                "subject:1",
                &input(next_request, original_revision, "old connection"),
                &RequestControl::new(
                    &old_connection,
                    expires,
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(1),
                ),
            )
            .err(),
        Some("session_closed")
    );
    assert_eq!(engine.request_floor("subject:1"), Ok(next_request - 1));
    assert_eq!(
        (engine.revision(), engine.input_revision()),
        (before_restart, token)
    );

    let fresh_connection = AtomicBool::new(false);
    engine
        .dispatch_connected(
            "subject:1",
            &input(next_request, original_revision, "new connection"),
            &RequestControl::new(
                &fresh_connection,
                expires,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            ),
        )
        .unwrap();
    let before_old_result = engine.revision();
    let current_view = engine.view().unwrap().clone();
    deferred.release.send(()).unwrap();
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("stale_ticket")
    );
    assert_eq!(engine.revision(), before_old_result);
    assert_eq!(engine.view().unwrap(), &current_view);
    assert_eq!(engine.input_revision(), token);

    let recovered_delivery = deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    assert_eq!(recovered_delivery["actor"], "subject:1");
    assert_eq!(recovered_delivery["payload"]["count"], 3);
    let recovered = next_extension_result(&mut engine).unwrap();
    assert_eq!(recovered.request_id, 0);
    assert_eq!(recovered.revision, before_old_result + 1);
    assert_eq!(engine.view().unwrap()["text"], "4");
    assert_eq!(engine.input_revision(), token);
    assert_eq!(engine.request_floor("subject:1"), Ok(next_request));
    assert_eq!(engine.request_floor("subject:2"), Ok(1));
    let events = deferred.application_events.lock().unwrap();
    assert_eq!(events.len(), 4);
    assert_eq!(events[0]["source"], "subject:1");
    assert_eq!(events[1]["source"], "subject:2");
    assert_eq!(events[2]["source"], "subject:1");
    assert_eq!(events[3]["source"], "dev.test.extension");
    assert_eq!(events[3]["causation"], recovered_delivery["id"]);
    assert_eq!(events[3]["depth"], 1);
    assert_eq!(engine.metrics().accepted, 3);
    assert_eq!(engine.metrics().extension_failed, 1);
    assert_eq!(
        engine.metrics().extension_last_error,
        Some("stale_ticket".into())
    );
    assert_eq!(engine.metrics().extension_committed, 1);
    assert_eq!(engine.metrics().extension_inflight, 0);
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));
}

#[test]
fn connected_inputs_continue_after_revocation_without_reauthorizing_extension() {
    let deferred = DeferredExtension::new();
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        Arc::clone(&deferred.evaluate),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let original_revision = engine.revision();
    let token = engine.input_revision();
    let old_connection = AtomicBool::new(false);
    let expires = Instant::now() + Duration::from_secs(30);
    engine
        .dispatch_connected(
            "subject:1",
            &input(1, original_revision, "inflight input"),
            &RequestControl::new(
                &old_connection,
                expires,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            ),
        )
        .unwrap();
    deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    engine
        .dispatch_connected(
            "subject:2",
            &input(1, original_revision, "queued input"),
            &RequestControl::new(
                &AtomicBool::new(false),
                expires,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            ),
        )
        .unwrap();
    let before_revoke = engine.revision();
    assert_eq!(engine.queue.len(), 1);
    engine.control("revoke read").unwrap();
    assert!(engine.queue.is_empty());
    assert_eq!(engine.revision(), before_revoke);
    assert_eq!(engine.control("start extension"), Err("permission_denied"));
    deferred.release.send(()).unwrap();
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("stale_ticket")
    );
    assert_eq!(engine.revision(), before_revoke);
    assert_eq!(engine.view().unwrap()["text"], "2");
    assert_eq!(engine.input_revision(), token);
    assert_eq!(engine.metrics().extension_inflight, 0);
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));

    old_connection.store(true, Ordering::Release);
    let next_request = engine.request_floor("subject:1").unwrap() + 1;
    assert_eq!(
        engine
            .dispatch_connected(
                "subject:1",
                &input(next_request, original_revision, "closed connection"),
                &RequestControl::new(
                    &old_connection,
                    expires,
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(1),
                ),
            )
            .err(),
        Some("session_closed")
    );
    assert_eq!(engine.request_floor("subject:1"), Ok(next_request - 1));
    engine
        .dispatch_connected(
            "subject:1",
            &input(next_request, original_revision, "new manual input"),
            &RequestControl::new(
                &AtomicBool::new(false),
                expires,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            ),
        )
        .unwrap();
    assert_eq!(engine.view().unwrap()["text"], "3");
    assert_eq!(engine.input_revision(), token);
    assert_eq!(engine.request_floor("subject:1"), Ok(next_request));
    assert_eq!(engine.control("start extension"), Err("permission_denied"));
    assert!(engine.poll_extension().is_none());
    assert_eq!(engine.metrics().extension_inflight, 0);
    assert_eq!(engine.metrics().extension_committed, 0);
    assert_eq!(engine.metrics().extension_failed, 1);
    assert_eq!(
        engine.metrics().extension_last_error,
        Some("stale_ticket".into())
    );
    assert_eq!(engine.metrics().accepted, 3);
    assert_eq!(deferred.application_events.lock().unwrap().len(), 3);
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));
}

#[test]
fn queued_old_generation_is_diagnosed_without_execution_and_new_delivery_recovers() {
    let deferred = DeferredExtension::new();
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        Arc::clone(&deferred.evaluate),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "inflight").unwrap();
    deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    send(&mut engine, 2, "queued before renewed consent").unwrap();
    assert_eq!(engine.queue.len(), 1);
    // Exercise the host's actual consent-generation change while deliveries
    // exist. Use the trusted Host directly here: normal approval, stop and
    // revocation proactively clear queued deliveries before they can be polled.
    engine
        .host
        .decide(
            "dev.test.extension",
            Capability::EventRead,
            Consent::Allow,
            Duration::from_secs(900),
        )
        .unwrap();
    let revision = engine.revision();
    deferred.release.send(()).unwrap();
    assert_eq!(
        next_extension_result(&mut engine).err(),
        Some("stale_ticket")
    );
    assert_eq!(engine.revision(), revision);
    assert_eq!(engine.metrics().extension_failed, 2);
    assert_eq!(
        engine.metrics().extension_last_error,
        Some("stale_ticket".into())
    );
    assert_eq!(engine.metrics().extension_inflight, 0);
    assert!(engine.queue.is_empty());
    assert_eq!(deferred.started.try_recv(), Err(mpsc::TryRecvError::Empty));

    send(&mut engine, 3, "new consent generation").unwrap();
    assert!(next_extension_result(&mut engine).is_ok());
    assert_eq!(engine.state["count"], 4);
    assert_eq!(engine.metrics().extension_committed, 1);
    assert_eq!(engine.metrics().extension_failed, 2);
    assert_eq!(
        engine.metrics().extension_last_error,
        Some("stale_ticket".into())
    );
}

#[test]
fn input_declaration_tokens_never_resurrect_after_changes_or_restart() {
    let mut engine = crate::test_support::engine(
        application(),
        None,
        Duration::from_secs(900),
        independent_evaluator(),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let original = engine.input_revision();
    send(&mut engine, 1, "renamed").unwrap();
    assert_ne!(engine.input_revision(), original);
    assert_eq!(
        engine
            .dispatch("subject:1", &input(2, engine.revision(), "old token"))
            .err(),
        Some("stale_revision")
    );
    send(&mut engine, 3, "restored").unwrap();
    assert_ne!(engine.input_revision(), original);
    send(&mut engine, 4, "small").unwrap();
    let small_token = engine.input_revision();
    assert_eq!(
        send(&mut engine, 5, "xx").err(),
        Some("input_too_large_or_invalid")
    );
    assert_eq!(engine.input_revision(), small_token);

    engine.control("stop app").unwrap();
    engine.control("start app").unwrap();
    send(&mut engine, 6, "removed").unwrap();
    let removed_token = engine.input_revision();
    assert_eq!(
        send(&mut engine, 7, "unavailable").err(),
        Some("input_unavailable")
    );
    assert_eq!(engine.input_revision(), removed_token);
    engine.control("stop app").unwrap();
    engine.control("start app").unwrap();
    assert!(engine.input_revision() > removed_token);
    assert_eq!(
        engine
            .dispatch("subject:1", &input(8, engine.revision(), "old mount"))
            .err(),
        Some("stale_revision")
    );
    send(&mut engine, 9, "new mount").unwrap();
    assert_eq!(engine.state["count"], 1);
}

#[test]
fn old_wire_future_revisions_and_failures_do_not_change_input_or_state() {
    let mut engine = crate::test_support::engine(
        application(),
        None,
        Duration::from_secs(900),
        independent_evaluator(),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    let request = parse_json(&input(1, 1, "valid")).unwrap();
    for bad in [json!(0), json!(2), json!(1.5)] {
        let mut bad_request = request.clone();
        bad_request["version"] = bad;
        assert_eq!(
            engine.dispatch("subject:1", &bad_request.to_string()).err(),
            Some("invalid_input")
        );
    }
    for bad in [Value::Null, json!(0), json!(1.5), json!(MAX_INTEGER + 1)] {
        let mut bad_request = request.clone();
        bad_request["inputRevision"] = bad;
        assert_eq!(
            engine.dispatch("subject:1", &bad_request.to_string()).err(),
            Some("invalid_input")
        );
    }
    let mut missing = request.clone();
    missing.as_object_mut().unwrap().remove("inputRevision");
    assert_eq!(
        engine.dispatch("subject:1", &missing.to_string()).err(),
        Some("invalid_input")
    );
    assert_eq!(engine.request_floor("subject:1"), Ok(0));
    assert_eq!(
        engine
            .dispatch("subject:1", &input(1, 2, "future presentation"))
            .err(),
        Some("stale_revision")
    );
    assert_eq!(
        send(&mut engine, 2, "invalid-output").err(),
        Some("invalid_application_output")
    );
    assert_eq!((engine.revision(), engine.input_revision()), (1, 1));
    assert_eq!(engine.state["count"], 0);
    send(&mut engine, 3, "valid").unwrap();
    assert_eq!((engine.revision(), engine.input_revision()), (2, 1));
}

#[test]
fn extension_completion_checks_independent_current_before_committing() {
    let deferred = DeferredExtension::new();
    let mut engine = crate::test_support::engine(
        application(),
        Some(extension()),
        Duration::from_secs(900),
        Arc::clone(&deferred.evaluate),
        crate::test_support::subject_ids(),
    )
    .unwrap();
    send(&mut engine, 1, "accepted before independent revocation").unwrap();
    deferred
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let revision = engine.revision();
    let state = engine.state.clone();
    deferred.release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(result) = engine.poll_extension_checked(&|_| Err("current_rejected")) {
            assert_eq!(result.err(), Some("current_rejected"));
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(engine.revision(), revision);
    assert_eq!(engine.state, state);
    assert!(!engine.has_extension_work());
    engine.shutdown_extension().unwrap();
}
