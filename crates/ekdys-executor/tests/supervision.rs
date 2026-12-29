#![cfg(unix)]

use ekdys_executor::{
    Cancellation, DeadlineStage, ExecutionReport, ExecutorError, MAX_REQUEST_FRAME_BYTES,
    MAX_SOURCE_BYTES, WorkerCommand, execute,
};
use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[path = "../../../tests/support/fault_worker.rs"]
mod fault_worker;
use fault_worker::fixture;

const SOURCE: &str = "globalThis.handle = input => input;";
const TIMEOUT: Duration = Duration::from_secs(5);

#[test]
fn interactive_frames_require_one_request_final_eof_and_successful_exit_then_recover() {
    use ekdys_executor::{InteractionStage as Stage, execute_interactive};
    for (mode, expected, stage) in [
        (
            "interactive-invalid-request",
            "worker_protocol",
            Stage::RequestValidation,
        ),
        (
            "interactive-untagged-request",
            "worker_protocol",
            Stage::RequestValidation,
        ),
        (
            "interactive-oversized-request",
            "worker_protocol",
            Stage::RequestRead,
        ),
        (
            "interactive-trailing",
            "worker_protocol",
            Stage::ResponseEof,
        ),
        (
            "interactive-second-frame",
            "worker_protocol",
            Stage::ResponseEof,
        ),
        (
            "interactive-failed-exit",
            "worker_exited",
            Stage::WorkerExit,
        ),
        (
            "interactive-late-exit",
            "worker_deadline_exceeded",
            Stage::AfterCleanup,
        ),
        (
            "interactive-runtime-error",
            "deadline_exceeded",
            Stage::ResponseValidation,
        ),
    ] {
        let directory = TestDirectory::new();
        let pid = directory.pid_file();
        let mut command = fixture(mode);
        command.arg(&pid);
        let mut report = ExecutionReport::default();
        let result = execute_interactive(
            command,
            SOURCE,
            "null",
            Instant::now() + Duration::from_millis(700),
            &Cancellation::default(),
            &mut report,
            |_| Ok(r#"{"reply":true}"#.into()),
        );
        assert_eq!(result.err(), Some(expected), "{mode}");
        let failure = report.interaction_failure.unwrap();
        assert_eq!(
            (failure.cause.stage, failure.cause.code()),
            (stage, expected),
            "{mode}"
        );
        if mode == "interactive-late-exit" {
            let prior = failure.prior.unwrap();
            assert_eq!((prior.stage, prior.code()), (Stage::WorkerExit, expected));
        } else {
            assert!(failure.prior.is_none());
        }
        assert_eq!(
            failure.worker.is_some(),
            mode == "interactive-runtime-error"
        );
        assert!(!process_exists(&pid), "unreaped {mode}");
        let mut fresh = report;
        assert_eq!(
            execute_interactive(
                fixture("interactive-ok"),
                SOURCE,
                "null",
                Instant::now() + TIMEOUT,
                &Cancellation::default(),
                &mut fresh,
                |raw| {
                    assert_eq!(raw, r#"{"request":true}"#);
                    Ok(r#"{"reply":true}"#.into())
                }
            )
            .unwrap(),
            r#"{"continued":true}"#
        );
        assert!(fresh.interaction_failure.is_none());
    }
}

#[test]
fn interactive_early_terminal_errors_never_dispatch_and_require_eof_exit_and_cleanup() {
    for (mode, expected) in [
        ("interactive-early-error", "deadline_exceeded"),
        ("interactive-early-success", "worker_protocol"),
        ("interactive-early-trailing", "worker_protocol"),
        ("interactive-early-failed-exit", "worker_exited"),
    ] {
        let directory = TestDirectory::new();
        let pid = directory.pid_file();
        let mut command = fixture(mode);
        command.arg(&pid);
        let mut report = ExecutionReport::default();
        let result = ekdys_executor::execute_interactive(
            command,
            SOURCE,
            "null",
            Instant::now() + TIMEOUT,
            &Cancellation::default(),
            &mut report,
            |_| panic!("terminal worker result reached domain callback"),
        );
        assert_eq!(result.err(), Some(expected), "{mode}");
        let failure = report.interaction_failure.unwrap();
        assert_eq!(failure.cause.code(), expected);
        assert_eq!(
            failure.cause.stage,
            if mode == "interactive-early-trailing" {
                ekdys_executor::InteractionStage::ResponseEof
            } else if mode == "interactive-early-failed-exit" {
                ekdys_executor::InteractionStage::WorkerExit
            } else {
                ekdys_executor::InteractionStage::RequestValidation
            }
        );
        assert!(report.cleanup_finished_us.is_some());
        assert!(!process_exists(&pid), "unreaped {mode}");
    }
    let result = ekdys_executor::execute_interactive(
        fixture("interactive-ok"),
        SOURCE,
        "null",
        Instant::now() + TIMEOUT,
        &Cancellation::default(),
        &mut ExecutionReport::default(),
        |_| Ok(r#"{"reply":true}"#.into()),
    );
    assert_eq!(result.unwrap(), r#"{"continued":true}"#);
}

#[test]
fn interactive_host_failure_invalid_reply_and_cancel_reap_before_delivery() {
    use ekdys_executor::{InteractionStage as Stage, execute_interactive};
    for mode in ["host-error", "invalid-reply", "cancel"] {
        let directory = TestDirectory::new();
        let pid = directory.pid_file();
        let mut command = fixture("interactive-ok");
        command.arg(&pid);
        let cancellation = Cancellation::default();
        let mut report = ExecutionReport::default();
        let result = execute_interactive(
            command,
            SOURCE,
            "null",
            Instant::now() + TIMEOUT,
            &cancellation,
            &mut report,
            |_| match mode {
                "host-error" => Err("peer_exchange_unknown"),
                "invalid-reply" => Ok(r#"{"x":1,"x":2}"#.into()),
                _ => {
                    cancellation.cancel();
                    Ok(r#"{"reply":true}"#.into())
                }
            },
        );
        assert_eq!(
            result.err(),
            Some(match mode {
                "host-error" => "peer_exchange_unknown",
                "invalid-reply" => "worker_protocol",
                _ => "worker_cancelled",
            })
        );
        let failure = report.interaction_failure.unwrap();
        let expected = match mode {
            "host-error" => (Stage::HostExchange, "host_exchange_failed"),
            "invalid-reply" => (Stage::ReplyWrite, "worker_protocol"),
            _ => (Stage::AfterCleanup, "worker_cancelled"),
        };
        assert_eq!((failure.cause.stage, failure.cause.code()), expected);
        assert!(report.cleanup_finished_us.is_some());
        assert!(!process_exists(&pid));
    }
    assert!(
        execute_interactive(
            fixture("interactive-ok"),
            SOURCE,
            "null",
            Instant::now() + TIMEOUT,
            &Cancellation::default(),
            &mut ExecutionReport::default(),
            |_| Ok(r#"{"reply":true}"#.into())
        )
        .is_ok()
    );
}

#[test]
fn interactive_final_cancellation_preserves_private_host_failure_without_logging_it() {
    let cancel = Cancellation::default();
    let mut report = ExecutionReport::default();
    let result = ekdys_executor::execute_interactive(
        fixture("interactive-ok"),
        SOURCE,
        "null",
        Instant::now() + TIMEOUT,
        &cancel,
        &mut report,
        |_| {
            cancel.cancel();
            Err("synthetic private callback detail")
        },
    );
    assert_eq!(result.err(), Some("worker_cancelled"));
    let failure = report.interaction_failure.unwrap();
    assert_eq!(
        failure.cause.stage,
        ekdys_executor::InteractionStage::AfterCleanup
    );
    assert_eq!(failure.cause.code(), "worker_cancelled");
    let prior = failure.prior.unwrap();
    assert_eq!(prior.stage, ekdys_executor::InteractionStage::HostExchange);
    assert_eq!(prior.code(), "host_exchange_failed");
    let encoded = serde_json::to_string(&failure).unwrap();
    assert!(!encoded.contains("private") && !encoded.contains("callback detail"));
    assert!(encoded.len() < 1024 && report.cleanup_finished_us.is_some());
}

fn run(mode: &str) -> Result<String, ExecutorError> {
    execute(
        fixture(mode),
        SOURCE,
        "null",
        TIMEOUT,
        &Cancellation::default(),
        &mut ExecutionReport::default(),
    )
}

fn assert_complete_execution(report: &ExecutionReport) {
    let elapsed = report.elapsed_us.expect("execution must have returned");
    let prepared = report.prepared_us.unwrap();
    let spawn_started = report.spawn_started_us.unwrap();
    let spawn_finished = report.spawn_finished_us.unwrap();
    let request_finished = report.request_finished_us.unwrap();
    let first_byte = report.response_first_byte_us.unwrap();
    let complete = report.response_complete_us.unwrap();
    let eof = report.response_eof_us.unwrap();
    let exited = report.worker_exited_us.unwrap();
    let validation = report.validation_finished_us.unwrap();
    let cleanup = report.cleanup_finished_us.unwrap();
    assert!(prepared <= spawn_started && spawn_started <= spawn_finished);
    assert!(spawn_finished <= request_finished && request_finished <= validation);
    assert!(spawn_finished <= first_byte && first_byte <= complete && complete <= eof);
    assert!(spawn_finished <= exited && exited <= validation && eof <= validation);
    assert!(validation <= cleanup && cleanup <= elapsed);
    assert!(report.idle_wait_us <= elapsed);
}

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-executor-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("test directory creation failed: {error}"),
            }
        }
    }

    fn pid_file(&self) -> PathBuf {
        self.0.join("worker.pid")
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn process_exists(pid_file: &Path) -> bool {
    let pid = fs::read_to_string(pid_file).expect("fixture reached the child process");
    let numeric_pid: u32 = pid.trim().parse().expect("fixture recorded a complete PID");
    assert!(numeric_pid > 0);
    Command::new("/bin/kill")
        .args(["-0", pid.trim()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

fn assert_reaped(pid_file: &Path) {
    // kill(0) succeeds for an unreaped zombie too. The active cancellation
    // test also checks a positive control, so an unavailable signal probe
    // cannot silently masquerade as successful child reaping.
    assert!(!process_exists(pid_file), "worker is still present");
}

#[test]
fn worker_group_signals_leave_host_alive_and_fresh_calls_recover() {
    let host_group = nix::unistd::getpgrp();
    let expected = serde_json::json!({"own": true, "separateParent": true});
    let actual = run("process-group").unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
        expected
    );
    let directory = TestDirectory::new();
    let pid_file = directory.pid_file();
    let mut command = fixture("terminate-own-group");
    command.arg(&pid_file);
    let mut report = ExecutionReport::default();
    let result = execute(
        command,
        SOURCE,
        "null",
        TIMEOUT,
        &Cancellation::default(),
        &mut report,
    );
    assert_reaped(&pid_file);
    assert_eq!(result, Err(ExecutorError::WorkerExited));
    assert!(report.cleanup_finished_us.is_some());
    assert_eq!(nix::unistd::getpgrp(), host_group);
    assert_eq!(run("echo").unwrap(), "null");
    let fresh = run("process-group").unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&fresh).unwrap(),
        expected
    );
}

#[test]
fn worker_observations_are_explicit_and_recover_after_rejected_reports() {
    let normal = run("echo");
    let directory = TestDirectory::new();
    let pid_file = directory.pid_file();
    let mut command = fixture("missing-worker");
    command.arg(&pid_file);
    let rejection = execute(
        command,
        SOURCE,
        "null",
        TIMEOUT,
        &Cancellation::default(),
        &mut ExecutionReport::default(),
    );
    assert_reaped(&pid_file);
    let recovered = run("echo");
    assert_eq!(normal.unwrap(), "null");
    assert_eq!(recovered.unwrap(), "null");
    assert_eq!(rejection, Err(ExecutorError::Protocol));
}

#[test]
fn worker_reports_require_complete_validation_and_reset_before_fresh_execution() {
    fn invoke(
        mode: &str,
        input: &str,
        report: &mut ExecutionReport,
    ) -> Result<String, ExecutorError> {
        let directory = TestDirectory::new();
        let pid_file = directory.pid_file();
        let mut command = fixture(mode);
        command.arg(&pid_file);
        let result = execute(
            command,
            SOURCE,
            input,
            TIMEOUT,
            &Cancellation::default(),
            report,
        );
        assert_reaped(&pid_file);
        result
    }

    let input = r#"{"text":"合成阶段 🦀","value":7}"#;
    let expected = serde_json::json!({
        "request_read_us": 5,
        "limits_applied_us": 3,
        "evaluation_finished_us": 11,
    });
    let mut report = ExecutionReport::default();
    assert_eq!(invoke("echo", input, &mut report).unwrap(), input);
    assert_complete_execution(&report);
    assert_eq!(report.worker, None);
    assert_eq!(invoke("worker-report", input, &mut report).unwrap(), input);
    assert_complete_execution(&report);
    assert_eq!(serde_json::to_value(report.worker).unwrap(), expected);

    for mode in [
        "missing-worker",
        "worker-report-type",
        "worker-report-missing-field",
        "worker-report-boolean",
        "worker-report-negative",
        "worker-report-float",
        "worker-report-null-field",
        "worker-report-overflow",
        "worker-report-reversed-limits",
        "worker-report-reversed-evaluation",
        "worker-report-extra-field",
        "worker-report-duplicate-field",
        "worker-report-escaped-duplicate-field",
        "worker-report-duplicate-outer-field",
        "worker-report-invalid-output",
        "worker-report-unknown-error",
    ] {
        // A valid prior observation must not survive a malformed new response,
        // even when the diagnostic object itself is valid but its data is not.
        let rejected = invoke(mode, input, &mut report);
        assert_eq!(rejected, Err(ExecutorError::Protocol), "fixture: {mode}");
        assert_eq!(report.worker, None, "fixture: {mode}");
        assert_complete_execution(&report);
        assert_eq!(invoke("worker-report", input, &mut report).unwrap(), input);
        assert_eq!(serde_json::to_value(report.worker).unwrap(), expected);
    }

    for (mode, value) in [
        ("worker-report-zero", 0_u64),
        ("worker-report-saturated", u64::MAX),
    ] {
        assert_eq!(invoke(mode, input, &mut report).unwrap(), "null");
        assert_complete_execution(&report);
        assert_eq!(
            serde_json::to_value(report.worker).unwrap(),
            serde_json::json!({
                "request_read_us": value,
                "limits_applied_us": value,
                "evaluation_finished_us": value,
            })
        );
    }
    assert_eq!(
        invoke("worker-report-error", input, &mut report),
        Err(ExecutorError::Runtime("script_execution"))
    );
    assert_complete_execution(&report);
    assert_eq!(serde_json::to_value(report.worker).unwrap(), expected);

    for (mode, error) in [
        ("worker-report-truncated", ExecutorError::Protocol),
        ("worker-report-then-fail", ExecutorError::WorkerExited),
    ] {
        assert_eq!(invoke(mode, input, &mut report), Err(error));
        assert_eq!(report.worker, None, "fixture: {mode}");
        assert!(report.cleanup_finished_us.is_some());
        if mode == "worker-report-truncated" {
            assert_eq!(report.response_complete_us, None);
            assert!(report.validation_finished_us.is_some());
        } else {
            assert_eq!(report.validation_finished_us, None);
        }
        assert_eq!(invoke("worker-report", input, &mut report).unwrap(), input);
        assert_eq!(serde_json::to_value(report.worker).unwrap(), expected);
    }
    assert_eq!(invoke("echo", input, &mut report).unwrap(), input);
    assert_complete_execution(&report);
    assert_eq!(report.worker, None);
}

#[test]
fn worker_limits_failure_is_distinct_and_reaped_before_fresh_execution() {
    let directory = TestDirectory::new();
    let pid_file = directory.pid_file();
    assert_eq!(run("echo").unwrap(), "null");
    let mut command = fixture("limits-unavailable");
    command.arg(&pid_file);
    let failure = execute(
        command,
        SOURCE,
        "null",
        TIMEOUT,
        &Cancellation::default(),
        &mut ExecutionReport::default(),
    );
    // The failure comes from a controlled exit, not an actual OS setrlimit
    // rejection. Reaping and fresh recovery still use the public executor.
    assert_reaped(&pid_file);
    let recovered = run("echo");
    assert_eq!(failure, Err(ExecutorError::LimitsUnavailable));
    assert_eq!(failure.unwrap_err().code(), "worker_limits_unavailable");
    assert_eq!(recovered.unwrap(), "null");
}

#[test]
fn valid_data_round_trip_and_vm_errors_keep_their_boundaries() {
    let input = r#"{"text":"'); do_not_execute(); //","中文":[true,null,1.25]}"#;
    assert_eq!(
        execute(
            fixture("echo"),
            SOURCE,
            input,
            TIMEOUT,
            &Cancellation::default(),
            &mut ExecutionReport::default()
        )
        .unwrap(),
        input
    );
    assert_eq!(
        run("error"),
        Err(ExecutorError::Runtime("script_execution"))
    );
    assert_eq!(run("unknown-error"), Err(ExecutorError::Protocol));
}

#[test]
fn resources_remain_available_until_the_terminal_frame_then_the_channel_closes() {
    use ekdys_core::{PluginProgram, PluginResource, ResourceReader};

    struct Reader(Result<(), &'static str>);
    impl ResourceReader for Reader {
        fn read_exact_at(&self, _: usize, output: &mut [u8]) -> Result<(), &'static str> {
            output.fill(b'x');
            self.0
        }
    }
    let resources = [PluginResource {
        name: "item".into(),
        bytes: 1,
        sha256: "a".repeat(64),
    }];
    let program = PluginProgram {
        resources: &resources,
        reader: Some(&Reader(Ok(()))),
        ..SOURCE.into()
    };
    for interactive in [false, true] {
        let mut report = ExecutionReport::default();
        let cancellation = Cancellation::default();
        let result = if interactive {
            ekdys_executor::execute_interactive(
                fixture("interactive-resource-ok"),
                program,
                "null",
                Instant::now() + TIMEOUT,
                &cancellation,
                &mut report,
                |_| Ok(r#"{"reply":true}"#.into()),
            )
        } else {
            execute(
                fixture("resource-ok"),
                program,
                "null",
                TIMEOUT,
                &cancellation,
                &mut report,
            )
            .map_err(ExecutorError::code)
        };
        assert_eq!(result.unwrap(), "true");
        assert!(report.response_eof_us.is_some());
        assert!(report.worker_exited_us.is_some());
        assert!(report.cleanup_finished_us.is_some());
    }

    // A resource request alone can never satisfy the terminal response.
    for read in [
        Ok(()),
        Err("package_resources_missing"),
        Err("package_resource_mismatch"),
    ] {
        let mut report = ExecutionReport::default();
        let result = execute(
            fixture("resource-no-terminal"),
            PluginProgram {
                reader: Some(&Reader(read)),
                ..program
            },
            "null",
            TIMEOUT,
            &Cancellation::default(),
            &mut report,
        );
        assert_eq!(
            result.unwrap_err().code(),
            read.err().unwrap_or("worker_protocol")
        );
        assert_eq!(report.response_first_byte_us, None);
        assert_eq!(report.response_complete_us, None);
        assert!(report.cleanup_finished_us.is_some());
    }
}

#[test]
fn fragmented_response_preserves_the_complete_value_and_following_calls_recover() {
    let directory = TestDirectory::new();
    let pid_file = directory.pid_file();
    let mut command = fixture("fragmented-response");
    command.arg(&pid_file);
    let input = format!(
        r#"{{"text":"分片响应 🦀","items":[true,null,1.25],"padding":"{}"}}"#,
        "x".repeat(8192)
    );
    let mut report = ExecutionReport::default();
    assert_eq!(
        execute(
            command,
            SOURCE,
            &input,
            TIMEOUT,
            &Cancellation::default(),
            &mut report
        )
        .unwrap(),
        input
    );
    assert_reaped(&pid_file);
    assert_complete_execution(&report);
    assert!(report.idle_wait_count > 0);
    assert!(report.idle_wait_us > 0);
    assert_eq!(run("echo").unwrap(), "null");
}

#[test]
fn response_eof_waits_for_successful_child_exit_and_following_calls_recover() {
    let directory = TestDirectory::new();
    let pid_file = directory.pid_file();
    let ready = pid_file.with_extension("ready");
    let release = pid_file.with_extension("release");
    let mut command = fixture("response-eof-then-exit");
    command.arg(&pid_file);
    let input = r#"{"text":"响应已结束，进程仍在收尾 🦀"}"#;
    let (completion, completed) = mpsc::sync_channel(1);
    let execution = thread::spawn(move || {
        let mut report = ExecutionReport::default();
        let result = execute(
            command,
            SOURCE,
            input,
            TIMEOUT,
            &Cancellation::default(),
            &mut report,
        );
        completion.send(()).unwrap();
        (result, report)
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while !ready.exists() && !execution.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
    let reached_eof = ready.exists();
    // This is an observation window for a deliberately withheld exit, not a
    // latency budget: the legal call must remain pending until release.
    let before_release = completed.recv_timeout(Duration::from_millis(50));
    let live_probe = fs::read_to_string(&pid_file).map(|pid| {
        Command::new("/bin/kill")
            .args(["-0", pid.trim()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    });
    // Release and join before asserting even when readiness or the process
    // probe failed. The fixture and executor also have independent deadlines.
    let released = fs::write(&release, b"finish cleanup");
    let joined = execution.join();

    released.unwrap();
    let (result, report) = joined.unwrap();
    assert!(
        reached_eof,
        "fixture did not reach the response EOF boundary"
    );
    assert_eq!(before_release, Err(mpsc::RecvTimeoutError::Timeout));
    assert!(live_probe.unwrap().unwrap().success(), "child exited early");
    assert_eq!(result.unwrap(), input);
    assert_complete_execution(&report);
    assert_reaped(&pid_file);
    assert_eq!(run("echo").unwrap(), "null");
}

#[test]
fn execution_observations_reset_across_rejection_failure_and_fresh_recovery() {
    let mut report = ExecutionReport::default();
    assert_eq!(report.elapsed_us, None);
    let cancellation = Cancellation::default();
    assert_eq!(
        execute(
            fixture("echo"),
            SOURCE,
            "null",
            TIMEOUT,
            &cancellation,
            &mut report
        )
        .unwrap(),
        "null"
    );
    assert_complete_execution(&report);

    let directory = TestDirectory::new();
    let pid_file = directory.pid_file();
    let mut command = fixture("echo");
    command.arg(&pid_file);
    assert_eq!(
        execute(
            command,
            &"x".repeat(MAX_SOURCE_BYTES + 1),
            "null",
            TIMEOUT,
            &cancellation,
            &mut report
        ),
        Err(ExecutorError::SourceTooLarge)
    );
    assert!(!pid_file.exists());
    report
        .elapsed_us
        .take()
        .expect("rejected invocation still has a terminal observation");
    assert_eq!(
        report,
        ExecutionReport::default(),
        "old success progress survived rejection"
    );

    assert_eq!(
        execute(
            WorkerCommand::new(directory.0.join("missing-worker")),
            SOURCE,
            "null",
            TIMEOUT,
            &cancellation,
            &mut report
        ),
        Err(ExecutorError::Spawn)
    );
    let spawn_started = report.spawn_started_us.unwrap();
    let spawn_finished = report.spawn_finished_us.unwrap();
    assert!(report.prepared_us.unwrap() <= spawn_started);
    assert!(spawn_started <= spawn_finished && spawn_finished <= report.elapsed_us.unwrap());
    assert_eq!(report.request_finished_us, None);
    assert_eq!(report.response_first_byte_us, None);
    assert_eq!(report.worker_exited_us, None);
    assert_eq!(report.cleanup_finished_us, None);
    assert_eq!(report.idle_wait_count, 0);

    let mut command = fixture("error");
    command.arg(&pid_file);
    assert_eq!(
        execute(command, SOURCE, "null", TIMEOUT, &cancellation, &mut report),
        Err(ExecutorError::Runtime("script_execution"))
    );
    assert_reaped(&pid_file);
    // A runtime error is decoded after a complete frame, EOF and successful exit.
    assert_complete_execution(&report);

    let mut command = fixture("partial-body");
    command.arg(&pid_file);
    assert_eq!(
        execute(command, SOURCE, "null", TIMEOUT, &cancellation, &mut report),
        Err(ExecutorError::Protocol)
    );
    assert_reaped(&pid_file);
    assert!(report.response_first_byte_us.is_some());
    assert_eq!(report.response_complete_us, None);
    assert!(report.response_eof_us.is_some());
    assert!(report.validation_finished_us.is_some());
    assert!(report.cleanup_finished_us.is_some());

    let mut command = fixture("response-then-fail");
    command.arg(&pid_file);
    assert_eq!(
        execute(command, SOURCE, "null", TIMEOUT, &cancellation, &mut report),
        Err(ExecutorError::WorkerExited)
    );
    assert_reaped(&pid_file);
    assert!(report.worker_exited_us.is_some());
    assert!(report.cleanup_finished_us.is_some());
    assert_eq!(
        report.validation_finished_us, None,
        "failed exit cannot authorize decoding"
    );

    let mut command = fixture("echo");
    command.arg(&pid_file);
    assert_eq!(
        execute(command, SOURCE, "null", TIMEOUT, &cancellation, &mut report).unwrap(),
        "null"
    );
    assert_reaped(&pid_file);
    assert_complete_execution(&report);
    // Reports expose only fixed numeric/null fields, never payloads or paths.
    let serialized = serde_json::to_value(report).unwrap();
    assert_eq!(serialized.as_object().unwrap().len(), 16);
    assert!(
        serialized
            .as_object()
            .unwrap()
            .values()
            .all(|value| value.is_null() || value.is_u64())
    );
}

#[test]
fn child_gets_no_inherited_environment_and_is_reaped_after_success() {
    const SENTINEL: &str = "EKDYS_SYNTHETIC_ENV_SENTINEL";
    const TEST: &str = "child_gets_no_inherited_environment_and_is_reaped_after_success";
    if std::env::var_os(SENTINEL).is_none() {
        // Set the parent environment in an isolated process; Rust 2024 forbids
        // mutating the concurrent test runner's global environment safely.
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(SENTINEL, "synthetic-only")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    assert_eq!(std::env::var(SENTINEL).unwrap(), "synthetic-only");
    let directory = TestDirectory::new();
    let pid_file = directory.pid_file();
    let mut command = fixture("environment");
    command.arg(&pid_file);
    let output = execute(
        command,
        SOURCE,
        "null",
        TIMEOUT,
        &Cancellation::default(),
        &mut ExecutionReport::default(),
    )
    .unwrap();
    let result: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(result["hasSecret"], false);
    assert_eq!(result["hasPath"], false);
    assert_eq!(result["cwd"], "/");
    assert_reaped(&pid_file);
}

#[test]
fn malformed_or_ambiguous_responses_never_become_success() {
    for mode in [
        "nothing",
        "partial-header",
        "partial-body",
        "empty-frame",
        "invalid-utf8",
        "invalid-json",
        "unknown-field",
        "duplicate-field",
        "escaped-duplicate-field",
        "wrong-version",
        "string-version",
        "float-version",
        "wrong-kind",
        "wrong-data-type",
        "missing-field",
        "invalid-output",
        "unsafe-output",
        "deep-output",
        "oversized-output",
        "extra-byte",
        "second-frame",
    ] {
        assert_eq!(run(mode), Err(ExecutorError::Protocol), "fixture: {mode}");
    }
}

#[test]
fn frame_size_is_bounded_before_allocating_an_untrusted_body() {
    assert_eq!(run("exact-frame-boundary").unwrap(), "null");
    assert_eq!(
        run("exact-frame-boundary-extra-byte"),
        Err(ExecutorError::Protocol)
    );
    assert_eq!(run("echo").unwrap(), "null");
    assert_eq!(run("early-oversized-header"), Err(ExecutorError::Protocol));
    // Force request backpressure while a child sends an invalid response before
    // reading anything. A write-then-read implementation would hang here.
    let source = "\0".repeat(MAX_SOURCE_BYTES);
    let input = format!("\"{}\"", "x".repeat(65_534));
    assert_eq!(
        execute(
            fixture("early-oversized-header"),
            &source,
            &input,
            TIMEOUT,
            &Cancellation::default(),
            &mut ExecutionReport::default()
        ),
        Err(ExecutorError::Protocol)
    );
}

#[test]
fn input_and_source_accept_their_exact_size_and_reject_one_byte_more() {
    let source = " ".repeat(MAX_SOURCE_BYTES);
    let input = format!("\"{}\"", "x".repeat(65_534));
    assert_eq!(
        execute(
            fixture("echo"),
            &source,
            &input,
            TIMEOUT,
            &Cancellation::default(),
            &mut ExecutionReport::default()
        )
        .unwrap(),
        input
    );
    assert_eq!(
        execute(
            fixture("echo"),
            &(source + " "),
            "null",
            TIMEOUT,
            &Cancellation::default(),
            &mut ExecutionReport::default()
        ),
        Err(ExecutorError::SourceTooLarge)
    );
    for input in [
        format!("\"{}\"", "x".repeat(65_535)),
        "{".into(),
        "{\"x\":1,\"x\":2}".into(),
    ] {
        assert_eq!(
            execute(
                fixture("echo"),
                SOURCE,
                &input,
                TIMEOUT,
                &Cancellation::default(),
                &mut ExecutionReport::default()
            ),
            Err(ExecutorError::InvalidInput)
        );
    }
}

#[test]
fn nonzero_exit_cannot_be_hidden_by_a_valid_response() {
    assert_eq!(run("exit"), Err(ExecutorError::WorkerExited));
    assert_eq!(run("response-then-fail"), Err(ExecutorError::WorkerExited));
}

#[test]
fn deadline_progress_survives_cleanup_and_new_calls_recover() {
    // Exercise socket backpressure with a large frame. Worst-case JSON escaping
    // is covered separately so it cannot consume this exchange's deadline.
    let source = " ".repeat(MAX_SOURCE_BYTES);
    let input = format!("\"{}\"", "x".repeat(65_534));
    let mut reports = Vec::new();
    assert_eq!(run("echo").unwrap(), "null");
    for mode in [
        "no-read",
        "read-then-hang",
        "response-then-hang",
        "response-eof-then-hang",
    ] {
        let directory = TestDirectory::new();
        let pid_file = directory.pid_file();
        let mut command = fixture(mode);
        command.arg(&pid_file);
        let response_marker = directory.0.join("responded");
        if mode.starts_with("response-") {
            command.arg(&response_marker);
        }
        let start = Instant::now();
        let mut execution = ExecutionReport::default();
        let error = execute(
            command,
            &source,
            &input,
            Duration::from_millis(750),
            &Cancellation::default(),
            &mut execution,
        )
        .unwrap_err();
        assert_eq!(error.code(), "worker_deadline_exceeded");
        assert!(start.elapsed() < TIMEOUT, "host failed to regain control");
        assert!(
            pid_file.is_file(),
            "{mode}: missing child PID: {execution:?}, {error:?}"
        );
        assert_reaped(&pid_file);
        let response_phase = if !mode.starts_with("response-") {
            "fixture_response_not_requested"
        } else if response_marker
            .try_exists()
            .expect("inspect the fixture response marker")
        {
            "fixture_response_flushed"
        } else {
            "fixture_response_not_confirmed"
        };
        assert!(execution.elapsed_us.unwrap() >= 750_000);
        assert!(execution.cleanup_finished_us.is_some());
        assert_eq!(
            execution.worker_exited_us, None,
            "cleanup must not claim an exchange-side exit"
        );
        assert_eq!(execution.validation_finished_us, None);
        assert_eq!(execution.worker, None);
        assert!(execution.idle_wait_count > 0 && execution.idle_wait_us > 0);
        assert_eq!(
            execution.response_eof_us.is_some(),
            mode == "response-eof-then-hang",
            "{mode}: {response_phase}: {execution:?}"
        );
        assert_eq!(
            execution.response_first_byte_us.is_some(),
            mode.starts_with("response-"),
            "{mode}: {response_phase}: {execution:?}"
        );
        assert_eq!(
            execution.response_complete_us.is_some(),
            mode.starts_with("response-"),
            "{mode}: {response_phase}: {execution:?}"
        );
        assert_eq!(run("echo").unwrap(), "null");
        let ExecutorError::DeadlineExceeded(report) = error else {
            panic!("deadline report missing: {error:?}");
        };
        reports.push((mode, report));
    }
    for (mode, report) in reports {
        assert_eq!(report.stage, DeadlineStage::Exchange, "{mode}: {report:?}");
        assert!(report.request_frame_bytes <= MAX_REQUEST_FRAME_BYTES + 4);
        assert!(report.request_written <= report.request_frame_bytes);
        assert!(
            !report.worker_exited,
            "cleanup must not replace the exchange observation"
        );
        if mode == "no-read" {
            assert!(report.request_written < report.request_frame_bytes);
        } else {
            assert_eq!(report.request_written, report.request_frame_bytes, "{mode}");
        }
        if mode.starts_with("response-") {
            assert_eq!(report.response_frame_bytes, Some(report.response_received));
            assert!(report.response_received > 4);
        } else {
            assert_eq!(report.response_received, 0);
            assert_eq!(report.response_frame_bytes, None);
        }
        assert_eq!(report.response_eof, mode == "response-eof-then-hang");
        // Only bounded numeric progress and static stage names may escape.
        let serialized = serde_json::to_value(report).unwrap();
        assert_eq!(serialized.as_object().unwrap().len(), 10);
        assert_eq!(serialized["stage"], report.stage.code());
        let elapsed = serialized["elapsed_ms"].as_u64().unwrap();
        let spawn_started = serialized["spawn_started_ms"].as_u64().unwrap();
        let spawn_finished = serialized["spawn_finished_ms"].as_u64().unwrap();
        assert!(spawn_started <= spawn_finished && spawn_finished <= elapsed);
        assert!(
            elapsed >= 750,
            "deadline observation must include its budget"
        );
    }
}

#[test]
fn pre_cancelled_calls_never_spawn_and_invalid_deadlines_are_rejected() {
    let directory = TestDirectory::new();
    let pid_file = directory.pid_file();
    let mut command = fixture("echo");
    command.arg(&pid_file);
    let cancellation = Cancellation::default();
    cancellation.cancel();
    assert!(cancellation.is_cancelled());
    assert_eq!(
        execute(
            command,
            SOURCE,
            "null",
            TIMEOUT,
            &cancellation,
            &mut ExecutionReport::default()
        ),
        Err(ExecutorError::Cancelled)
    );
    assert!(!pid_file.exists());
    for timeout in [Duration::ZERO, Duration::MAX] {
        assert_eq!(
            execute(
                fixture("echo"),
                SOURCE,
                "null",
                timeout,
                &Cancellation::default(),
                &mut ExecutionReport::default()
            ),
            Err(ExecutorError::InvalidLimits)
        );
    }
}

#[test]
fn cancellation_during_channel_preparation_refuses_spawn_and_a_fresh_call_recovers() {
    let directory = TestDirectory::new();
    let pid_file = directory.pid_file();
    let mut command = fixture("echo");
    command.arg(&pid_file);
    let observations = Cell::new(0_u8);
    // Permit entry and frame preparation, then publish a monotonic stop at
    // the next control observation. The real child fixture distinguishes a
    // refusal before spawn from starting and immediately cleaning up a child.
    let stopped = || {
        let observed = observations.get().saturating_add(1);
        observations.set(observed);
        observed >= 3
    };
    let mut execution = ExecutionReport::default();
    let result = execute(
        command,
        SOURCE,
        "null",
        Duration::from_secs(1),
        &stopped,
        &mut execution,
    );
    assert_eq!(result, Err(ExecutorError::Cancelled));
    assert!(execution.prepared_us.is_some());
    assert_eq!(execution.spawn_started_us, None);
    assert_eq!(execution.spawn_finished_us, None);
    assert_eq!(execution.request_finished_us, None);
    assert_eq!(execution.response_first_byte_us, None);
    assert_eq!(execution.cleanup_finished_us, None);
    assert!(execution.elapsed_us.is_some());
    assert!(!pid_file.exists());

    let mut command = fixture("echo");
    command.arg(&pid_file);
    let mut recovered = ExecutionReport::default();
    assert_eq!(
        execute(
            command,
            SOURCE,
            "{\"recovered\":true}",
            Duration::from_secs(1),
            &Cancellation::default(),
            &mut recovered,
        )
        .unwrap(),
        "{\"recovered\":true}"
    );
    assert_complete_execution(&recovered);
    assert!(pid_file.exists());
    assert!(!process_exists(&pid_file));
}

#[test]
fn cancellation_reclaims_an_active_child_and_does_not_poison_following_calls() {
    for mode in ["no-read", "response-then-hang", "response-eof-then-hang"] {
        let directory = TestDirectory::new();
        let pid_file = directory.pid_file();
        let mut command = fixture(mode);
        command.arg(&pid_file);
        // Response modes cancel after the valid frame was flushed, with or
        // without EOF, while successful child exit is still pending.
        let ready = if mode != "no-read" {
            let marker = directory.0.join("responded");
            command.arg(&marker);
            marker
        } else {
            pid_file.clone()
        };
        let cancellation = Cancellation::default();
        let trigger = cancellation.clone();
        let active_pid = pid_file.clone();
        let canceller = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !ready.exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(2));
            }
            assert!(
                ready.exists(),
                "fixture failed to reach the intended cancellation boundary"
            );
            assert!(process_exists(&active_pid), "live child PID probe failed");
            trigger.cancel();
        });
        let mut execution = ExecutionReport::default();
        let result = execute(
            command,
            SOURCE,
            "null",
            TIMEOUT,
            &cancellation,
            &mut execution,
        );
        canceller.join().unwrap();
        assert_eq!(result, Err(ExecutorError::Cancelled));
        assert_reaped(&pid_file);
        assert!(execution.elapsed_us.is_some());
        assert!(execution.cleanup_finished_us.is_some());
        assert_eq!(execution.worker_exited_us, None);
        assert_eq!(execution.validation_finished_us, None);
        assert_eq!(execution.worker, None);
    }
    for mode in ["partial-body", "error", "invalid-output"] {
        assert!(run(mode).is_err());
    }
    assert_eq!(run("echo").unwrap(), "null");
}

#[test]
fn spawn_failure_is_explicit_and_does_not_create_a_worker() {
    let directory = TestDirectory::new();
    assert_eq!(
        execute(
            WorkerCommand::new(directory.0.join("missing-worker")),
            SOURCE,
            "null",
            TIMEOUT,
            &Cancellation::default(),
            &mut ExecutionReport::default()
        ),
        Err(ExecutorError::Spawn)
    );
}
