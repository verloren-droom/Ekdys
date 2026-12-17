#![cfg(unix)]

#[cfg(feature = "quickjs")]
use ekdys_core::parse_json;
use ekdys_core::{PluginEntry, PluginProgram};
use ekdys_executor::{Cancellation, ExecutionReport, ExecutorError, WorkerCommand};
use std::time::Duration;

const SOURCE: &str = include_str!("../../../tests/fixtures/plugins/probe-js/plugin.js");

fn worker<'a>(source: impl Into<PluginProgram<'a>>, input: &str) -> Result<String, ExecutorError> {
    let mut report = ExecutionReport::default();
    let result = ekdys_executor::execute(
        WorkerCommand::new(env!("CARGO_BIN_EXE_ekdys-worker")),
        source,
        input,
        Duration::from_secs(3),
        &Cancellation::default(),
        &mut report,
    );
    if result.is_err() {
        eprintln!("worker execution: {report:?}");
    }
    result
}

#[cfg(feature = "quickjs")]
#[test]
fn actual_worker_runs_the_js_probe_with_bounded_json() {
    for input in [
        "null",
        "true",
        "0.99999999999999994",
        r#"{"text":"中文","nested":[1,null]}"#,
    ] {
        let result = parse_json(&worker(SOURCE, input).unwrap()).unwrap();
        assert_eq!(result["capability"], "host.echo");
        assert_eq!(result["payload"], parse_json(input).unwrap());
    }
}

#[cfg(feature = "quickjs")]
#[test]
fn actual_worker_isolates_host_capabilities_and_recovers_after_vm_deadline() {
    let inspect = r#"
        globalThis.handle = () => ({
            filesystem: typeof std,
            system: typeof os,
            process: typeof process,
            moduleLoader: typeof require,
            network: typeof fetch,
            environment: typeof Deno,
            priorInvocation: typeof invocationMarker,
        });
    "#;
    let expected = serde_json::json!({
        "filesystem": "undefined", "system": "undefined",
        "process": "undefined", "moduleLoader": "undefined",
        "network": "undefined", "environment": "undefined",
        "priorInvocation": "undefined",
    });
    assert_eq!(
        parse_json(&worker(inspect, "null").unwrap()).unwrap(),
        expected
    );

    let mut report = ExecutionReport::default();
    let result = ekdys_executor::execute(
        WorkerCommand::new(env!("CARGO_BIN_EXE_ekdys-worker")),
        "globalThis.handle = input => { globalThis.invocationMarker = input; while (true) {} };",
        "\"synthetic-marker\"",
        Duration::from_secs(3),
        &Cancellation::default(),
        &mut report,
    );
    assert_eq!(
        result.unwrap_err(),
        ExecutorError::Runtime("deadline_exceeded")
    );
    assert!(report.worker.is_some(), "{report:?}");
    assert!(report.response_eof_us.is_some(), "{report:?}");
    assert!(report.cleanup_finished_us.is_some(), "{report:?}");
    assert_eq!(
        parse_json(&worker(inspect, "null").unwrap()).unwrap(),
        expected
    );
    assert!(worker(SOURCE, "true").is_ok());
}

#[test]
fn unsupported_entry_never_runs_js_or_opens_a_peer_exchange() {
    use ekdys_executor::execute_interactive;
    use std::time::Instant;

    #[cfg(feature = "quickjs")]
    let unsupported = [PluginEntry::Lua];
    #[cfg(not(feature = "quickjs"))]
    let unsupported = [PluginEntry::Lua, PluginEntry::JavaScript];
    let unavailable = "runtime_backend_unavailable";
    for entry in unsupported {
        let program = PluginProgram {
            main: entry,
            ..SOURCE.into()
        };
        assert_eq!(worker(program, "null").unwrap_err().code(), unavailable);
        let mut report = ExecutionReport::default();
        let result = execute_interactive(
            WorkerCommand::new(env!("CARGO_BIN_EXE_ekdys-worker")),
            program,
            "null",
            Instant::now() + Duration::from_secs(3),
            &Cancellation::default(),
            &mut report,
            |_| panic!("unavailable backend requested an exchange"),
        );
        assert_eq!(result.unwrap_err(), unavailable, "{report:?}");
    }
    #[cfg(feature = "quickjs")]
    assert!(worker(SOURCE, "null").is_ok());
}
