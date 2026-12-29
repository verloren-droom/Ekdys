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

#[cfg(feature = "quickjs")]
#[test]
fn large_resources_cross_the_process_boundary_only_in_requested_ranges() {
    use ekdys_core::{PluginResource, ResourceReader};
    use std::sync::Mutex;

    const TITLE_OFFSET: usize = 5 * 1024 * 1024 * 1024;
    const TITLE: &str = "aé";

    #[derive(Default)]
    struct Observed(Mutex<Vec<(usize, usize)>>);
    impl ResourceReader for Observed {
        fn read_exact_at(&self, offset: usize, output: &mut [u8]) -> Result<(), &'static str> {
            self.0.lock().unwrap().push((offset, output.len()));
            if offset >= TITLE_OFFSET {
                let start = offset - TITLE_OFFSET;
                output.copy_from_slice(&TITLE.as_bytes()[start..start + output.len()]);
            } else {
                output.fill(b'a');
            }
            Ok(())
        }
    }
    let reader = Observed::default();
    let asset = |name: &str, bytes| PluginResource {
        name: name.into(),
        bytes,
        sha256: "a".repeat(64),
    };
    let resources = [asset("huge.bin", TITLE_OFFSET), asset("title", TITLE.len())];
    let program = |source| PluginProgram {
        source,
        resources: &resources,
        reader: Some(&reader),
        main: PluginEntry::JavaScript,
    };
    assert_eq!(
        worker(program("globalThis.handle = () => 1;"), "null").unwrap(),
        "1"
    );
    assert!(reader.0.lock().unwrap().is_empty());
    let source = r#"
        globalThis.handle = () => {
            const r = globalThis.__ekdysResources;
            let denied = 0;
            for (const read of [
                () => r.load("huge.bin"),
                () => r.load("title", { offset: 1, length: 3 }),
                () => r.load("title", { offset: -1 }),
                () => r.load("title", { length: 1.1 }),
                () => r.load("title", { offset: 4 }),
                () => r.load("title", { length: NaN }),
                () => r.load("title", { length: "1" }),
                () => r.load("title", { type: "json" }),
                () => r.load("title", null),
                () => r.load("title", { type: "text", offset: 2 }),
            ]) {
                try { read() } catch { ++denied; }
            }
            const part = r.load("huge.bin", { type: "bytes", offset: 2 ** 32 + 1, length: 262147 });
            return [denied, r.size("huge.bin"), part.length, part[262146],
                r.load("title", { type: "text" }), r.load("title", { offset: 1, type: "text" }),
                r.load("title", { offset: 3 }).length, r.load("missing")];
        };
    "#;
    let result = worker(program(source), "null").unwrap();
    assert_eq!(result, r#"[10,5368709120,262147,97,"aé","é",0,null]"#);
    assert_eq!(
        *reader.0.lock().unwrap(),
        [
            (TITLE_OFFSET + 2, 1),
            (4294967297, 262144),
            (4295229441, 3),
            (TITLE_OFFSET, 3),
            (TITLE_OFFSET + 1, 2)
        ]
    );
}
