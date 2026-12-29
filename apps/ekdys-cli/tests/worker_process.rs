#![cfg(unix)]

use ekdys_cli::host::CallError;
use ekdys_core::{Capability, Consent, Host, HostError, Manifest, parse_json};
use ekdys_executor::{Cancellation, ExecutionReport, ExecutorError};
use std::{
    io::Write,
    process::{Command, Stdio},
    time::Duration,
};

const CLI: &str = env!("CARGO_BIN_EXE_ekdys-cli");
#[path = "support/channel.rs"]
mod channel;
#[cfg(target_os = "macos")]
#[path = "support/inheritance.rs"]
mod inheritance;
#[path = "support/worker.rs"]
mod worker_artifact;
const SOURCE: &str = include_str!("../../../tests/fixtures/plugins/probe-js/plugin.js");

#[test]
#[cfg(target_os = "macos")]
fn worker_rejects_redirected_channels_before_request_and_recovers() {
    channel::rejects_redirected_endpoints_and_recovers(&worker_artifact::executable());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "only invoked by the bounded redirected-channel fixture with its exact arguments"]
fn macos_redirected_channel_child() {
    channel::redirected_child();
}

#[test]
#[cfg(target_os = "macos")]
fn worker_rejects_inherited_descriptors_before_request_and_recovers() {
    inheritance::check(&worker_artifact::executable());
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "only invoked by the bounded inheritance fixture with its exact arguments"]
fn macos_inherited_descriptor_child() {
    inheritance::child();
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "requires an explicitly packaged and verified macOS App Sandbox worker"]
fn signed_sandbox_worker_executes_cancels_reaps_and_requires_current_host_authority() {
    let path = std::path::PathBuf::from(
        std::env::var_os("EKDYS_TEST_SANDBOX_WORKER").expect("explicit signed worker path"),
    );
    assert!(path.is_absolute());
    let mut report = ExecutionReport::default();
    let invoke = |source: &str,
                  input: &str,
                  signal: &dyn ekdys_executor::CancellationSignal,
                  report: &mut ExecutionReport| {
        ekdys_executor::execute(
            ekdys_executor::WorkerCommand::new(&path),
            source,
            input,
            Duration::from_secs(1),
            signal,
            report,
        )
    };
    let stop = Cancellation::default();
    let (mut host, id) = authorized_host();
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    let output = invoke(SOURCE, "17", &stop, &mut report).unwrap();
    assert_eq!(parse_json(&output).unwrap()["payload"], 17);
    assert!(report.worker.is_some() && report.cleanup_finished_us.is_some());
    host.decide(&id, Capability::Echo, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert_eq!(
        host.finish_call(&id, ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );

    assert_eq!(
        invoke("throw new Error('synthetic');", "null", &stop, &mut report),
        Err(ExecutorError::Runtime("script_execution"))
    );
    assert!(report.cleanup_finished_us.is_some());
    let started = std::time::Instant::now();
    let cancelled = || started.elapsed() >= Duration::from_millis(20);
    assert_eq!(
        invoke("while(true) {}", "null", &cancelled, &mut report),
        Err(ExecutorError::Cancelled)
    );
    assert!(report.cleanup_finished_us.is_some());
    assert_eq!(
        invoke("while(true) {}", "null", &stop, &mut report),
        Err(ExecutorError::Runtime("deadline_exceeded"))
    );
    assert!(report.cleanup_finished_us.is_some());
    assert_eq!(
        invoke(
            "globalThis.privateValue = 1; globalThis.handle = x => x;",
            "true",
            &stop,
            &mut report
        )
        .unwrap(),
        "true"
    );
    assert_eq!(
        invoke(
            "globalThis.handle = () => typeof privateValue;",
            "null",
            &stop,
            &mut report
        )
        .unwrap(),
        r#""undefined""#
    );
    assert!(
        report.response_eof_us.is_some()
            && report.worker_exited_us.is_some()
            && report.cleanup_finished_us.is_some()
    );
    host.decide(
        &id,
        Capability::Echo,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    host.enable(&id).unwrap();
    let fresh = host.begin_call(&id, Capability::Echo).unwrap();
    assert_eq!(
        parse_json(&invoke(SOURCE, "19", &stop, &mut report).unwrap()).unwrap()["payload"],
        19
    );
    host.finish_call(&id, fresh, Capability::Echo).unwrap();
    channel::rejects_redirected_endpoints_and_recovers(&path);
    inheritance::check(&path);
}

#[path = "../../../tests/support/process.rs"]
mod process;

fn worker(source: &str, input: &str) -> Result<String, ExecutorError> {
    observed_worker(source, input, &mut ExecutionReport::default())
}

fn observed_worker(
    source: &str,
    input: &str,
    report: &mut ExecutionReport,
) -> Result<String, ExecutorError> {
    ekdys_executor::execute(
        ekdys_executor::WorkerCommand::new(worker_artifact::executable()),
        source,
        input,
        Duration::from_secs(3),
        &Cancellation::default(),
        report,
    )
}

fn authorized_host() -> (Host, String) {
    let manifest = Manifest::parse(include_str!(
        "../../../tests/fixtures/plugins/probe-js/plugin.json"
    ))
    .unwrap();
    let id = manifest.name.clone();
    let mut host = Host::new().unwrap();
    host.install(manifest).unwrap();
    host.decide(
        &id,
        Capability::Echo,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    host.enable(&id).unwrap();
    (host, id)
}

#[test]
fn cli_handles_non_utf8_arguments_without_panicking() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let invalid = OsString::from_vec(vec![0xff]);
    let mut command = Command::new(CLI);
    command.arg(&invalid);
    let (output, timed_out) = process::run(command, false, false).unwrap();
    assert!(!timed_out);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.starts_with(b"usage: ekdys-cli "));
    assert!(!output.stderr.windows(8).any(|part| part == b"panicked"));
    // A path keeps its native bytes and reaches package lookup rather than argv conversion.
    let missing = std::env::temp_dir().join(format!("ekdys-missing-{}", std::process::id()));
    for subcommand in ["inspect", "run", "fixture", "widget-fixture"] {
        let mut command = Command::new(CLI);
        command.arg(subcommand).arg(missing.join(&invalid));
        let (output, timed_out) = process::run(command, false, false).unwrap();
        assert!(!timed_out);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"package_unreadable\n");
    }
}

#[test]
fn worker_rejects_arguments_and_cli_mode_then_a_fresh_protocol_call_succeeds() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    let rejected = [
        OsString::from("--m1-worker"),
        OsString::from("--help"),
        OsString::from_vec(vec![0xff]),
    ]
    .map(|argument| {
        let mut command = Command::new(worker_artifact::executable());
        command.arg(argument).env_clear().current_dir("/");
        process::run(command, false, false).unwrap()
    });
    let mut old_mode = Command::new(CLI);
    old_mode.arg("--m1-worker").env_clear().current_dir("/");
    let (cli_output, cli_timeout) = process::run(old_mode, false, false).unwrap();
    let mut report = ExecutionReport::default();
    let recovered = ekdys_executor::execute(
        ekdys_executor::WorkerCommand::new(worker_artifact::executable()),
        "globalThis.handle = input => input;",
        r#"{"request":"fresh protocol after rejected invocation"}"#,
        Duration::from_secs(1),
        &Cancellation::default(),
        &mut report,
    );

    for (output, timed_out) in rejected {
        assert!(!timed_out, "argument rejection exceeded the CLI deadline");
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"worker_arguments_invalid\n");
    }
    assert!(!cli_timeout, "removed CLI mode exceeded the CLI deadline");
    assert_eq!(cli_output.status.code(), Some(1));
    assert!(cli_output.stdout.is_empty());
    assert!(cli_output.stderr.starts_with(b"usage: ekdys-cli "));
    assert_eq!(
        recovered.unwrap(),
        r#"{"request":"fresh protocol after rejected invocation"}"#,
    );
    assert!(report.worker.is_some());
    assert!(report.response_eof_us.is_some());
    assert!(report.worker_exited_us.is_some());
    assert!(report.cleanup_finished_us.is_some());
}

#[test]
fn actual_worker_closes_its_response_with_a_peer_duplicate_still_open() {
    use std::{
        io::{self, Read},
        net::Shutdown,
        os::{fd::OwnedFd, unix::net::UnixStream},
        process::{Child, ExitStatus},
        thread,
        time::Instant,
    };

    struct OwnedChild(Option<Child>);

    impl OwnedChild {
        fn cleanup(&mut self) -> io::Result<ExitStatus> {
            let child = self.0.as_mut().unwrap();
            let status = match child.try_wait()? {
                Some(status) => status,
                None => {
                    child.kill()?;
                    child.wait()?
                }
            };
            self.0.take();
            Ok(status)
        }
    }

    impl Drop for OwnedChild {
        fn drop(&mut self) {
            if self.0.is_some() {
                let _ = self.cleanup();
            }
        }
    }

    let echo = "globalThis.handle = input => input;";
    for (source, expected_kind, expected_data, resources, trailing) in [
        (echo, "ok", "null", false, false),
        (
            "throw new Error('private diagnostic');",
            "error",
            "script_execution",
            false,
            false,
        ),
        (echo, "ok", "null", true, false),
        (echo, "ok", "null", true, true),
    ] {
        let mut body = serde_json::json!({
            "protocolVersion": 1,
            "mode": "call",
            "source": source,
            "input": "null",
        });
        if resources {
            body["resources"] = serde_json::json!([
                {"name":"logo.png","bytes":3,"sha256":"a".repeat(64)}
            ]);
        }
        let body = serde_json::to_vec(&body).unwrap();
        let mut request = (body.len() as u32).to_be_bytes().to_vec();
        request.extend_from_slice(&body);
        let deadline = Instant::now() + Duration::from_secs(1);
        let (mut socket, held_peer, mut child) = ekdys_executor::with_launch(
            Some(deadline),
            || Ok(()),
            io::Error::other("test launch admission unavailable"),
            || {
                let (socket, peer) = UnixStream::pair()?;
                socket.set_write_timeout(Some(Duration::from_secs(1)))?;
                // Keep this CLOEXEC duplicate through EOF/exit observation;
                // dropping it would hide a worker that only closes stdout.
                let held_peer = peer.try_clone()?;
                let mut command = Command::new(worker_artifact::executable());
                command
                    .env_clear()
                    .stdin(Stdio::from(OwnedFd::from(peer.try_clone()?)))
                    .stdout(Stdio::from(OwnedFd::from(peer)))
                    .stderr(Stdio::null());
                let child = OwnedChild(Some(command.spawn()?));
                drop(command);
                Ok((socket, held_peer, child))
            },
        )
        .unwrap();
        let mut response = Vec::new();
        let mut eof = false;
        let mut exited = None;
        let observed = (|| -> io::Result<()> {
            socket.write_all(&request)?;
            if !resources {
                socket.shutdown(Shutdown::Write)?;
            }
            socket.set_nonblocking(true)?;
            while Instant::now() < deadline && (!eof || exited.is_none()) {
                if !eof {
                    let mut buffer = [0; 1_024];
                    match socket.read(&mut buffer) {
                        Ok(0) => {
                            eof = true;
                            if resources {
                                // Resource requests keep the input open until the worker
                                // has finished writing. A late extra byte must still fail.
                                if trailing {
                                    socket.write_all(b"!")?;
                                }
                                socket.shutdown(Shutdown::Write)?;
                            }
                        }
                        Ok(count) => {
                            if response.len() + count > ekdys_executor::MAX_FRAME_BYTES + 4 {
                                return Err(io::ErrorKind::InvalidData.into());
                            }
                            response.extend_from_slice(&buffer[..count]);
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                            ) => {}
                        Err(error) => return Err(error),
                    }
                }
                if exited.is_none() {
                    exited = child.0.as_mut().unwrap().try_wait()?;
                }
                if !eof || exited.is_none() {
                    thread::sleep(Duration::from_millis(1));
                }
            }
            Ok(())
        })();
        // Reap the direct child before any assertion, including timeout/error.
        // The duplicate remains open until after both observations and cleanup.
        let cleanup = child.cleanup();
        let held_open = held_peer.try_clone();
        drop(held_peer);
        drop(socket);
        drop(child);

        observed.unwrap();
        drop(held_open.unwrap());
        let cleanup = cleanup.unwrap();
        assert_eq!(
            exited,
            Some(cleanup),
            "worker failed to exit before deadline"
        );
        assert_eq!(cleanup.code(), Some(i32::from(trailing)));
        assert!(response.len() >= 4, "worker did not return a frame header");
        let length = u32::from_be_bytes(response[..4].try_into().unwrap()) as usize;
        assert!((1..=ekdys_executor::MAX_FRAME_BYTES).contains(&length));
        assert_eq!(
            response.len(),
            length + 4,
            "response must be one full frame"
        );
        let response: serde_json::Value = serde_json::from_slice(&response[4..]).unwrap();
        assert_eq!(response["protocolVersion"], 1);
        assert_eq!(response["kind"], expected_kind);
        assert_eq!(response["data"], expected_data);
        assert!(response["worker"].is_object());
        assert!(eof, "complete frame must also reach EOF");
    }
}

#[test]
fn actual_worker_reports_runtime_failures_then_a_new_call_succeeds() {
    for (source, code) in [
        ("throw new Error('private diagnostic');", "script_execution"),
        ("globalThis.handle = async () => null;", "async_unsupported"),
        ("globalThis.handle = () => undefined;", "invalid_output"),
        (
            "globalThis.handle = () => 'x'.repeat(20 * 1024 * 1024);",
            "script_execution",
        ),
        ("while (true) {}", "deadline_exceeded"),
    ] {
        assert_eq!(worker(source, "null").unwrap_err().code(), code);
    }
    assert_eq!(
        worker("globalThis.handle = x => x;", "true").unwrap(),
        "true"
    );
}

#[test]
fn worker_error_allowlist_matches_every_current_runtime_error() {
    use ekdys_runtime::RuntimeError;
    for error in [
        RuntimeError::InvalidLimits,
        RuntimeError::SourceTooLarge,
        RuntimeError::InputTooLarge,
        RuntimeError::InvalidInput,
        RuntimeError::BackendUnavailable,
        RuntimeError::Initialization,
        RuntimeError::Script,
        RuntimeError::MissingHandler,
        RuntimeError::AsyncUnsupported,
        RuntimeError::OutputTooLarge,
        RuntimeError::InvalidOutput,
        RuntimeError::DeadlineExceeded,
    ] {
        assert!(ekdys_executor::Response::failure(error.code()).is_ok());
    }
}

#[test]
fn worker_has_no_ambient_host_capability_or_previous_global_state() {
    let source = "globalThis.privateValue = 1; globalThis.handle = () => [typeof process, typeof require, typeof fetch, typeof document];";
    assert_eq!(
        worker(source, "null").unwrap(),
        r#"["undefined","undefined","undefined","undefined"]"#
    );
    assert_eq!(
        worker("globalThis.handle = () => typeof privateValue;", "null").unwrap(),
        "\"undefined\""
    );
}

#[test]
fn worker_result_does_not_override_host_authorization_or_revocation() {
    let (mut host, id) = authorized_host();
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    let output = worker(SOURCE, "null").unwrap();
    assert_eq!(parse_json(&output).unwrap()["capability"], "host.echo");
    host.decide(&id, Capability::Echo, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert_eq!(
        host.finish_call(&id, ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    assert!(matches!(
        host.begin_call(&id, Capability::Echo),
        Err(HostError::Disabled)
    ));
}

#[test]
fn authorized_worker_rejects_invalid_numeric_actions_and_recovers() {
    let (mut host, id) = authorized_host();
    let action = |expression| {
        let source = format!(
            "globalThis.handle = () => ({{capability: 'host.echo', payload: {{value: {expression}}}}});"
        );
        ekdys_cli::host::execute_authorized(&host, &id, Capability::Echo, || {
            worker(&source, "null").map_err(CallError::from)
        })
    };
    assert_eq!(
        action("new Number(7)").unwrap(),
        parse_json(r#"{"value":7}"#).unwrap()
    );
    assert_eq!(
        ekdys_cli::host::execute_authorized(&host, &id, Capability::Echo, || {
            worker("globalThis.handle = () => ['host.echo', [1, 2]];", "null")
                .map_err(CallError::from)
        }),
        Err("invalid_action".into())
    );
    assert_eq!(
        action("[1, 2]").unwrap(),
        parse_json(r#"{"value":[1,2]}"#).unwrap()
    );
    for (expression, expected) in [
        ("new Number(NaN)", "invalid_output"),
        ("[new Number(Infinity)]", "invalid_output"),
        (
            "Object.assign(new Number(1), {[Symbol.toPrimitive]: () => NaN})",
            "invalid_output",
        ),
        (
            "Object.assign(new Number(1), {valueOf() {throw new TypeError('private');}})",
            "invalid_output",
        ),
        (
            "Object.assign(new Number(1), {valueOf() {while (true) {}}})",
            "deadline_exceeded",
        ),
    ] {
        let error = action(expression).unwrap_err();
        assert_eq!(error.code(), expected, "{expression}");
        assert_eq!(error.deadline_report(), None);
        assert_eq!(
            action("new Number(11)").unwrap(),
            parse_json(r#"{"value":11}"#).unwrap()
        );
    }
    assert_eq!(
        action("Object.assign(new Number(NaN), {valueOf() {return 5;}})").unwrap(),
        parse_json(r#"{"value":5}"#).unwrap()
    );

    host.decide(&id, Capability::Echo, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert_eq!(
        ekdys_cli::host::execute_authorized(&host, &id, Capability::Echo, || panic!(
            "revoked action must not start a worker"
        )),
        Err("plugin_disabled".into())
    );
    host.decide(
        &id,
        Capability::Echo,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    host.enable(&id).unwrap();
    let recovered = ekdys_cli::host::execute_authorized(&host, &id, Capability::Echo, || {
        worker(SOURCE, "13").map_err(CallError::from)
    })
    .unwrap();
    assert_eq!(recovered, parse_json("13").unwrap());
}

#[test]
fn worker_actions_cannot_claim_record_authority_or_approve_themselves() {
    let (host, id) = authorized_host();
    let call = |source: &str| {
        ekdys_cli::host::execute_authorized(&host, &id, Capability::Echo, || {
            worker(source, "17").map_err(CallError::from)
        })
    };
    assert_eq!(call(SOURCE).unwrap(), parse_json("17").unwrap());
    for source in [
        "globalThis.handle = () => ({capability:'host.record.read',payload:null});",
        "globalThis.handle = () => ({capability:'host.record.write',payload:null});",
    ] {
        assert_eq!(call(source), Err("capability_changed".into()));
        assert_eq!(call(SOURCE).unwrap(), parse_json("17").unwrap());
    }
    assert_eq!(
        call("globalThis.handle = () => ({capability:'host.echo',payload:null,approved:true});"),
        Err("invalid_action".into())
    );
    for capability in [Capability::RecordRead, Capability::RecordWrite] {
        assert!(matches!(
            host.begin_call(&id, capability),
            Err(HostError::Undeclared)
        ));
        assert_eq!(
            ekdys_cli::host::execute_authorized(&host, &id, capability, || panic!(
                "unsupported record action must not start a worker"
            )),
            Err("unsupported_action".into())
        );
    }
    assert_eq!(call(SOURCE).unwrap(), parse_json("17").unwrap());
}

#[test]
fn internal_worker_rejects_invalid_request_without_data_output() {
    let valid =
        br#"{"protocolVersion":1,"mode":"call","source":"globalThis.handle = () => null;","input":"null"}"#;
    let unknown =
        br#"{"protocolVersion":1,"mode":"call","source":"","input":"null","approved":true}"#;
    let duplicate =
        br#"{"protocolVersion":1,"mode":"call","source":"","source":"","input":"null"}"#;
    let mut frames = Vec::new();
    for body in [unknown.as_slice(), duplicate.as_slice(), b"\xff"] {
        let mut frame = (body.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(body);
        frames.push(frame);
    }
    let mut extra = (valid.len() as u32).to_be_bytes().to_vec();
    extra.extend_from_slice(valid);
    extra.push(0);
    frames.push(extra);
    // This declaration is in range and must be rejected for a missing body.
    frames.push((1_048_577_u32).to_be_bytes().to_vec());
    frames.push(
        u32::try_from(ekdys_executor::MAX_REQUEST_FRAME_BYTES + 1)
            .unwrap()
            .to_be_bytes()
            .to_vec(),
    );
    frames.push(vec![0, 0]);
    for frame in frames {
        channel::rejects_invalid_frame(&worker_artifact::executable(), &frame);
    }
    assert_eq!(worker("globalThis.handle = x => x;", "19").unwrap(), "19");
    let large_source = " ".repeat(512 * 1024) + "globalThis.handle = x => x;";
    assert_eq!(worker(&large_source, "20").unwrap(), "20");
}

#[test]
fn actual_worker_stage_observations_survive_runtime_failure_then_reset_and_recover() {
    let mut report = ExecutionReport::default();
    let assert_stages = |report: &ExecutionReport| {
        let worker = report
            .worker
            .expect("internal worker must report its own stages");
        assert!(worker.limits_applied_us <= worker.request_read_us);
        assert!(worker.request_read_us <= worker.evaluation_finished_us);
        assert!(report.response_complete_us.is_some());
        assert!(report.validation_finished_us.is_some());
        assert!(report.cleanup_finished_us.is_some());
    };
    assert_eq!(
        observed_worker("globalThis.handle = x => x;", "true", &mut report).unwrap(),
        "true"
    );
    assert_stages(&report);
    assert_eq!(
        observed_worker(
            "throw new Error('private diagnostic');",
            "null",
            &mut report
        ),
        Err(ExecutorError::Runtime("script_execution"))
    );
    assert_stages(&report);
    // Rejection before spawn must erase the previous process-local report.
    assert_eq!(
        observed_worker(SOURCE, "{", &mut report),
        Err(ExecutorError::InvalidInput)
    );
    assert!(report.worker.is_none());
    assert!(report.spawn_started_us.is_none());
    assert_eq!(
        observed_worker("globalThis.handle = x => x;", "null", &mut report).unwrap(),
        "null"
    );
    assert_stages(&report);
    let encoded = serde_json::to_string(&report.worker).unwrap();
    assert!(!encoded.contains("private"));
}
