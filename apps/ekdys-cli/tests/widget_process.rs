#![cfg(unix)]

use ekdys_cli::host::widget::{WidgetSession, WidgetSnapshot};
use ekdys_cli::host::{CallError, execute_authorized};
use ekdys_core::{Capability, Consent, Host, Manifest};
use ekdys_executor::{Cancellation, DeadlineStage, ExecutorError};
use serde::Deserialize;
use serde_json::Value;
use std::{fs, path::PathBuf, process::Command, time::Duration};

#[path = "support/worker.rs"]
mod worker_artifact;
const TTL: Duration = Duration::from_secs(30);

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn source(language: &str) -> String {
    fs::read_to_string(root().join(format!(
        "tests/fixtures/plugins/widget-{language}/plugin.js"
    )))
    .expect("widget source required; build the TS fixture with npm --prefix sdk/ts test")
}

fn manifest() -> Manifest {
    Manifest::parse(
        &fs::read_to_string(root().join("tests/fixtures/plugins/widget-js/plugin.json")).unwrap(),
    )
    .unwrap()
}

fn enable(host: &mut Host, manifest: Manifest) -> String {
    let id = manifest.name.clone();
    host.install(manifest).unwrap();
    host.decide(&id, Capability::Echo, Consent::Allow, TTL)
        .unwrap();
    host.enable(&id).unwrap();
    id
}

fn enabled() -> (Host, String) {
    let mut host = Host::new().unwrap();
    let id = enable(&mut host, manifest());
    (host, id)
}

// Use the production boundary so worker data never grants its own authority.
fn evaluate(host: &Host, id: &str, source: &str, input: &str) -> Result<String, CallError> {
    let payload = execute_authorized(host, id, Capability::Echo, || {
        ekdys_executor::execute(
            ekdys_executor::WorkerCommand::new(worker_artifact::executable()),
            source,
            input,
            Duration::from_secs(1),
            &Cancellation::default(),
            &mut ekdys_executor::ExecutionReport::default(),
        )
        .map_err(CallError::from)
    })?;
    serde_json::to_string(&payload).map_err(|_| "invalid_output".into())
}

fn mount(host: &Host, id: &str, source: &str) -> WidgetSession {
    WidgetSession::mount(host, id, |input| evaluate(host, id, source, input)).unwrap()
}

fn snapshot(session: &WidgetSession, host: &Host) -> Value {
    serde_json::to_value(session.snapshot(host).unwrap()).unwrap()
}

fn never_execute(_: &str) -> Result<String, CallError> {
    panic!("an invalid or stale widget action reached the worker")
}

#[test]
fn fresh_snapshot_reads_require_current_authorization_and_a_fresh_session() {
    let source = source("js");
    for change in ["revoke", "disable", "reinstall", "grant_revision"] {
        let (mut host, id) = enabled();
        let mut session = mount(&host, &id, &source);
        let increment = session.action(&host, 1, "increment").unwrap();
        session
            .dispatch(&host, increment, |input| {
                evaluate(&host, &id, &source, input)
            })
            .unwrap();
        let delivered = snapshot(&session, &host);
        assert_eq!(delivered["state"]["count"], 1);
        let pending = session.action(&host, 2, "reset").unwrap();
        let (other_host, _) = enabled();
        assert_eq!(session.snapshot(&other_host).unwrap_err(), "stale_ticket");
        assert_eq!(snapshot(&session, &host), delivered);

        match change {
            "revoke" => host
                .decide(&id, Capability::Echo, Consent::Deny, Duration::ZERO)
                .unwrap(),
            "disable" => host.disable(&id).unwrap(),
            "reinstall" => host.uninstall(&id).unwrap(),
            "grant_revision" => host
                .decide(&id, Capability::Echo, Consent::Allow, TTL)
                .unwrap(),
            _ => unreachable!(),
        }
        if change == "grant_revision" {
            let fresh = host.begin_call(&id, Capability::Echo).unwrap();
            host.finish_call(&id, fresh, Capability::Echo).unwrap();
        } else {
            assert!(host.begin_call(&id, Capability::Echo).is_err());
            assert!(WidgetSession::mount(&host, &id, never_execute).is_err());
        }
        assert_eq!(session.snapshot(&host).unwrap_err(), "stale_ticket");
        assert_eq!(
            session.action(&host, 2, "increment").unwrap_err(),
            "stale_ticket"
        );
        assert_eq!(session.revision(), 2);
        // A previously delivered caller-owned copy remains available.
        assert_eq!(delivered["state"]["count"], 1);

        match change {
            "revoke" => {
                host.decide(&id, Capability::Echo, Consent::Allow, TTL)
                    .unwrap();
                host.enable(&id).unwrap();
            }
            "disable" => host.enable(&id).unwrap(),
            "reinstall" => assert_eq!(enable(&mut host, manifest()), id),
            "grant_revision" => {}
            _ => unreachable!(),
        }
        assert_eq!(session.snapshot(&host).unwrap_err(), "stale_ticket");
        assert_eq!(
            session.dispatch(&host, pending, never_execute),
            Err("stale_ticket".into())
        );
        let mut replacement = mount(&host, &id, &source);
        assert_eq!(snapshot(&replacement, &host)["state"]["count"], 0);
        let fresh = replacement.action(&host, 1, "increment").unwrap();
        replacement
            .dispatch(&host, fresh, |input| evaluate(&host, &id, &source, input))
            .unwrap();
        assert_eq!(snapshot(&replacement, &host)["state"]["count"], 1);
        assert_eq!(session.snapshot(&host).unwrap_err(), "stale_ticket");
        assert_eq!(delivered["state"]["count"], 1);
    }
}

#[test]
fn shared_raw_widget_fixtures_agree_with_rust() {
    #[derive(Deserialize)]
    struct Fixture {
        name: String,
        text: String,
        valid: bool,
    }
    let fixtures: Vec<Fixture> = serde_json::from_str(
        &fs::read_to_string(root().join("tests/fixtures/widgets.json")).unwrap(),
    )
    .unwrap();
    assert!(!fixtures.is_empty());
    for fixture in fixtures {
        assert_eq!(
            WidgetSnapshot::parse(&fixture.text).is_ok(),
            fixture.valid,
            "{}",
            fixture.name
        );
    }
}

#[test]
fn ts_and_js_keep_identical_widget_state_across_fresh_workers() {
    let (host, id) = enabled();
    let js = source("js");
    let ts = source("ts");
    let mut direct = mount(&host, &id, &js);
    let mut compiled = mount(&host, &id, &ts);
    assert_eq!(snapshot(&direct, &host), snapshot(&compiled, &host));
    assert_eq!(direct.revision(), 1);
    for count in 1..=64 {
        for (session, source) in [(&mut direct, &js), (&mut compiled, &ts)] {
            let ticket = session
                .action(&host, session.revision(), "increment")
                .unwrap();
            session
                .dispatch(&host, ticket, |input| evaluate(&host, &id, source, input))
                .unwrap();
            assert_eq!(session.snapshot(&host).unwrap().state()["count"], count);
            assert_eq!(session.revision(), count as u64 + 1);
        }
        assert_eq!(snapshot(&direct, &host), snapshot(&compiled, &host));
    }
    for (session, source) in [(&mut direct, &js), (&mut compiled, &ts)] {
        let accepted = snapshot(session, &host);
        let redraw = serde_json::json!({
            "widgetVersion": 1, "state": accepted["state"], "event": null, "granted": [],
        });
        let output = evaluate(&host, &id, source, &redraw.to_string()).unwrap();
        let rendered = WidgetSnapshot::parse(&output).unwrap();
        assert_eq!(serde_json::to_value(rendered).unwrap(), accepted);
        let reset = session.action(&host, session.revision(), "reset").unwrap();
        session
            .dispatch(&host, reset, |input| evaluate(&host, &id, source, input))
            .unwrap();
        assert_eq!(session.snapshot(&host).unwrap().state()["count"], 0);
    }
    assert_eq!(snapshot(&direct, &host), snapshot(&compiled, &host));
}

#[test]
fn only_the_first_ticket_for_a_view_can_advance_the_state() {
    let (host, id) = enabled();
    let source = source("js");
    let mut session = mount(&host, &id, &source);
    let first = session.action(&host, 1, "increment").unwrap();
    let second = session.action(&host, 1, "increment").unwrap();
    session
        .dispatch(&host, first, |input| evaluate(&host, &id, &source, input))
        .unwrap();
    let accepted = snapshot(&session, &host);
    assert!(session.dispatch(&host, second, never_execute).is_err());
    assert_eq!(snapshot(&session, &host), accepted);
    assert_eq!(session.revision(), 2);
}

#[test]
fn unknown_stale_and_cross_session_host_or_plugin_actions_are_rejected() {
    let (mut host, id) = enabled();
    let source = source("js");
    let mut session = mount(&host, &id, &source);
    assert!(session.action(&host, 0, "increment").is_err());
    assert!(session.action(&host, 2, "increment").is_err());
    assert!(session.action(&host, 1, "not-displayed").is_err());

    let mut sibling = mount(&host, &id, &source);
    let cross_session = session.action(&host, 1, "increment").unwrap();
    assert!(
        sibling
            .dispatch(&host, cross_session, never_execute)
            .is_err()
    );
    let (other_host, _) = enabled();
    assert!(session.action(&other_host, 1, "increment").is_err());
    let cross_host = session.action(&host, 1, "increment").unwrap();
    assert!(
        session
            .dispatch(&other_host, cross_host, never_execute)
            .is_err()
    );

    let mut other_manifest = manifest();
    other_manifest.name = "dev.ekdys.other-widget".into();
    let other_id = enable(&mut host, other_manifest);
    let mut other_plugin = mount(&host, &other_id, &source);
    let cross_plugin = session.action(&host, 1, "increment").unwrap();
    assert!(
        other_plugin
            .dispatch(&host, cross_plugin, never_execute)
            .is_err()
    );
    assert_eq!(session.revision(), 1);
    assert_eq!(sibling.revision(), 1);
    assert_eq!(other_plugin.revision(), 1);
}

#[test]
fn counter_session_recovers_from_timeout_then_requires_a_new_session_after_revocation() {
    let (mut host, id) = enabled();
    let good = source("js");
    let mut session = mount(&host, &id, &good);
    let assert_counter = |host: &Host, session: &WidgetSession, count: u64, revision| {
        assert_eq!(session.revision(), revision);
        assert_eq!(
            snapshot(session, host),
            serde_json::json!({
                "widgetVersion": 1,
                "state": {"count": count},
                "view": {
                    "trayLabel": "Counter",
                    "statusItems": [{"id":"counter", "label":format!("Count: {count}"), "action":"increment"}],
                    "text": format!("Count: {count}"),
                    "actions": [
                        {"id": "increment", "label": "Increment"},
                        {"id": "reset", "label": "Reset"},
                    ],
                },
            })
        );
    };
    assert_counter(&host, &session, 0, 1);

    let first = session.action(&host, 1, "increment").unwrap();
    session
        .dispatch(&host, first, |input| evaluate(&host, &id, &good, input))
        .unwrap();
    assert_counter(&host, &session, 1, 2);

    let increment = session.action(&host, 2, "increment").unwrap();
    let old_reset = session.action(&host, 2, "reset").unwrap();
    // Run the actual widget calculation, then stall before returning its
    // candidate snapshot. The production worker's VM deadline must reject it.
    let stalled = format!(
        "{good}\nconst calculate = globalThis.handle;\n\
         globalThis.handle = input => {{\n\
         const candidate = calculate(input);\n\
         if (candidate.payload.state.count !== 2) throw new Error('wrong_transition');\n\
         while (true) {{}}\n\
         }};"
    );
    let vm_error = session
        .dispatch(&host, increment, |input| {
            evaluate(&host, &id, &stalled, input)
        })
        .unwrap_err();
    assert_eq!(vm_error.code(), "deadline_exceeded");
    assert_eq!(vm_error.deadline_report(), None);
    assert_counter(&host, &session, 1, 2);

    let python = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .expect("Python 3 is required for the local worker deadline fixture");
    assert!(python.status.success());
    let python = PathBuf::from(String::from_utf8(python.stdout).unwrap().trim());
    assert!(python.is_absolute());
    let pending = session.action(&host, 2, "increment").unwrap();
    let mut observed = None;
    let deadline_error = session
        .dispatch(&host, pending, |input| {
            let payload = execute_authorized(&host, &id, Capability::Echo, || {
                let mut command = ekdys_executor::WorkerCommand::new(&python);
                command
                    .arg(root().join("crates/ekdys-executor/tests/fixtures/worker.py"))
                    .arg("response-eof-then-hang");
                ekdys_executor::execute(
                    command,
                    &good,
                    input,
                    Duration::from_millis(750),
                    &Cancellation::default(),
                    &mut ekdys_executor::ExecutionReport::default(),
                )
                .map_err(|error| {
                    observed = Some(error);
                    CallError::from(error)
                })
            })?;
            serde_json::to_string(&payload).map_err(|_| "invalid_output".into())
        })
        .unwrap_err();
    let Some(ExecutorError::DeadlineExceeded(report)) = observed else {
        panic!("expected the real executor's parent deadline report");
    };
    assert_eq!(report.stage, DeadlineStage::Exchange);
    assert_eq!(report.request_written, report.request_frame_bytes);
    assert!(report.response_frame_bytes.is_some());
    assert!(report.response_received > 4);
    assert!(report.response_eof);
    assert!(!report.worker_exited);
    assert_eq!(deadline_error.code(), "worker_deadline_exceeded");
    assert_eq!(deadline_error.deadline_report(), Some(report));
    assert_eq!(deadline_error, CallError::from(observed.unwrap()));
    assert_counter(&host, &session, 1, 2);

    // Reuse this captured error only to check mount's propagation. This is a
    // controlled callback, not a second real deadline or worker execution.
    assert_eq!(
        WidgetSession::mount(&host, &id, |_| Err(deadline_error)).unwrap_err(),
        deadline_error
    );
    assert_counter(&host, &session, 1, 2);

    let recovered = session.action(&host, 2, "increment").unwrap();
    session
        .dispatch(&host, recovered, |input| evaluate(&host, &id, &good, input))
        .unwrap();
    assert_counter(&host, &session, 2, 3);
    assert_eq!(
        session.dispatch(&host, old_reset, never_execute),
        Err("stale_widget_action".into())
    );
    assert_counter(&host, &session, 2, 3);

    let reset = session.action(&host, 3, "reset").unwrap();
    session
        .dispatch(&host, reset, |input| evaluate(&host, &id, &good, input))
        .unwrap();
    assert_counter(&host, &session, 0, 4);

    let delivered = snapshot(&session, &host);
    let revoked = session.action(&host, 4, "increment").unwrap();
    host.decide(&id, Capability::Echo, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert!(session.action(&host, 4, "increment").is_err());
    let denied = execute_authorized(&host, &id, Capability::Echo, || {
        panic!("revoked permission must not start a worker")
    })
    .unwrap_err();
    assert_eq!(denied.code(), "plugin_disabled");
    assert_eq!(denied.deadline_report(), None);
    host.decide(&id, Capability::Echo, Consent::Allow, TTL)
        .unwrap();
    host.enable(&id).unwrap();
    let revoked_error = session.dispatch(&host, revoked, never_execute).unwrap_err();
    assert_eq!(revoked_error.code(), "stale_ticket");
    assert_eq!(revoked_error.deadline_report(), None);
    assert!(session.action(&host, 4, "increment").is_err());
    assert_eq!(session.snapshot(&host).unwrap_err(), "stale_ticket");
    assert_eq!(session.revision(), 4);
    assert_eq!(delivered["state"]["count"], 0);

    let mut replacement = mount(&host, &id, &good);
    assert_counter(&host, &replacement, 0, 1);
    let fresh = replacement.action(&host, 1, "increment").unwrap();
    replacement
        .dispatch(&host, fresh, |input| evaluate(&host, &id, &good, input))
        .unwrap();
    assert_counter(&host, &replacement, 1, 2);
    assert_eq!(session.snapshot(&host).unwrap_err(), "stale_ticket");
    assert_eq!(session.revision(), 4);
    assert_eq!(delivered["state"]["count"], 0);
}

#[test]
fn malformed_or_failing_worker_output_preserves_state_and_recovers() {
    let (host, id) = enabled();
    let good = source("js");
    let mut session = mount(&host, &id, &good);
    for (bad, expected) in [
        ("throw new Error('private diagnostic');", "script_execution"),
        ("while (true) {}", "deadline_exceeded"),
        (
            "globalThis.handle = () => ({capability:'host.status',payload:null});",
            "capability_changed",
        ),
        (
            "globalThis.handle = () => ({capability:'host.echo',payload:{widgetVersion:2,state:null,view:{text:'bad',actions:[]}}});",
            "invalid_widget_snapshot",
        ),
        (
            "globalThis.handle = () => ({capability:'host.echo',payload:{widgetVersion:1,state:null,view:{text:'bad',actions:[{id:'same',label:'a'},{id:'same',label:'b'}]}}});",
            "invalid_widget_snapshot",
        ),
    ] {
        let accepted = snapshot(&session, &host);
        let revision = session.revision();
        let ticket = session.action(&host, revision, "increment").unwrap();
        assert_eq!(
            session.dispatch(&host, ticket, |input| evaluate(&host, &id, bad, input)),
            Err(expected.into())
        );
        assert_eq!(snapshot(&session, &host), accepted);
        assert_eq!(session.revision(), revision);
        let retry = session.action(&host, revision, "increment").unwrap();
        session
            .dispatch(&host, retry, |input| evaluate(&host, &id, &good, input))
            .unwrap();
        assert_eq!(session.revision(), revision + 1);
    }
}
