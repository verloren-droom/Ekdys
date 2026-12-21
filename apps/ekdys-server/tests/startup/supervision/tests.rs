use super::*;
use std::{io::Write, os::unix::process::ExitStatusExt, sync::mpsc};

const TIMEOUT: Duration = Duration::from_secs(5);

fn shell(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]).stdin(Stdio::null());
    command
}

fn run(script: &str) -> io::Result<(Output, bool)> {
    ChildOwner::spawn(shell(script), OutputMode::Capture, OutputMode::Capture)?.finish(TIMEOUT)
}

#[test]
fn startup_child_waits_for_other_descriptor_setup_then_runs_normally() {
    let (started, ready) = mpsc::sync_channel(0);
    let (finished, result) = mpsc::channel();
    let (worker, early) = ekdys_executor::with_descriptor_setup(
        None,
        || Ok(()),
        io::Error::other("descriptor setup unavailable"),
        || {
            let worker = thread::spawn(move || {
                started.send(()).unwrap();
                finished.send(run("printf ready")).unwrap();
            });
            ready.recv_timeout(TIMEOUT).map_err(io::Error::other)?;
            let early = result.recv_timeout(Duration::from_millis(100));
            Ok((worker, early))
        },
    )
    .unwrap();
    worker.join().unwrap();
    assert!(matches!(early, Err(mpsc::RecvTimeoutError::Timeout)));
    let (output, timed_out) = result.recv().unwrap().unwrap();
    assert!(!timed_out && output.status.success());
    assert_eq!(output.stdout, b"ready");
}

#[test]
fn finite_output_reaches_both_budgets_rejects_one_extra_byte_and_recovers() {
    // All commands use shell builtins and own no descendants. The oversized
    // commands retain their output after writing, so EOF cannot hide the fault.
    let normal = run("printf '%s' normal; printf '%s' diagnostic >&2; exit 7");
    let exact = run(&format!(
        "printf '%{MAX_STDOUT_BYTES}s' x; printf '%{MAX_STDERR_BYTES}s' y >&2; exit 7"
    ));
    let oversized_stdout = run(&format!(
        "printf '%{}s' x; kill -STOP \"$$\"; exit 7",
        MAX_STDOUT_BYTES + 1
    ));
    let oversized_stderr = run(&format!(
        "printf '%{}s' y >&2; kill -STOP \"$$\"; exit 7",
        MAX_STDERR_BYTES + 1
    ));
    let recovered = run("printf '%s' recovered; printf '%s' fresh >&2; exit 7");

    // finish owns capture closure and direct-child cleanup before any result
    // escapes; complete the recovery attempt before inspecting the failures.
    let (normal, timed_out) = normal.unwrap();
    assert!(!timed_out);
    assert_eq!(normal.status.code(), Some(7));
    assert_eq!(normal.stdout, b"normal");
    assert_eq!(normal.stderr, b"diagnostic");

    let (exact, timed_out) = exact.unwrap();
    assert!(!timed_out, "the exact budgets must permit EOF");
    assert_eq!(exact.status.code(), Some(7));
    assert_eq!(exact.stdout.len(), MAX_STDOUT_BYTES);
    assert_eq!(exact.stderr.len(), MAX_STDERR_BYTES);
    assert_eq!(exact.stdout.last(), Some(&b'x'));
    assert_eq!(exact.stderr.last(), Some(&b'y'));
    assert!(
        exact.stdout[..MAX_STDOUT_BYTES - 1]
            .iter()
            .all(|byte| *byte == b' ')
    );
    assert!(
        exact.stderr[..MAX_STDERR_BYTES - 1]
            .iter()
            .all(|byte| *byte == b' ')
    );

    for (failure, stream) in [(oversized_stdout, "stdout"), (oversized_stderr, "stderr")] {
        let error = failure.expect_err("one extra byte must fail while its writer remains open");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{stream}");
        assert_eq!(
            error.to_string(),
            format!("startup {stream} exceeded its byte budget")
        );
    }

    let (recovered, timed_out) = recovered.unwrap();
    assert!(!timed_out);
    assert_eq!(recovered.status.code(), Some(7));
    assert_eq!(recovered.stdout, b"recovered");
    assert_eq!(recovered.stderr, b"fresh");
}

#[test]
fn interactive_lines_keep_original_capture_and_an_explicit_larger_budget_stays_bounded() {
    const LIMIT: usize = MAX_STDOUT_BYTES + 1_024;
    let mut command = shell(
        "printf 'prompt\\n'; IFS= read -r reply; [ \"$reply\" = acknowledge ] || exit 9; printf '%8192s\\n' candidate; printf '%s' diagnostic >&2; IFS= read -r reply; [ \"$reply\" = commit ] || exit 9; printf 'completed\\n'; exit 7",
    );
    command.stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn_with_stdout_limit(
        command,
        OutputMode::Capture,
        OutputMode::Capture,
        LIMIT,
    )
    .unwrap();
    let mut input = owner.take_stdin().unwrap();
    let deadline = Instant::now() + TIMEOUT;
    let mut offset = 0;
    assert_eq!(
        owner
            .stdout_line_after(&mut offset, deadline)
            .unwrap()
            .unwrap(),
        b"prompt\n"
    );
    input.write_all(b"acknowledge\n").unwrap();
    let candidate = owner
        .stdout_line_after(&mut offset, deadline)
        .unwrap()
        .unwrap();
    assert_eq!(candidate.len(), 8_193);
    assert!(candidate.ends_with(b"candidate\n"));
    input.write_all(b"commit\n").unwrap();
    assert_eq!(
        owner
            .stdout_line_after(&mut offset, deadline)
            .unwrap()
            .unwrap(),
        b"completed\n"
    );
    assert!(
        owner
            .stdout_line_after(&mut offset, deadline)
            .unwrap()
            .is_none()
    );
    drop(input);
    let (output, timed_out) = owner.finish_at(deadline).unwrap();
    assert!(!timed_out);
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(
        output.stdout,
        [b"prompt\n".as_slice(), &candidate, b"completed\n"].concat()
    );
    assert_eq!(output.stderr, b"diagnostic");

    let oversized = ChildOwner::spawn_with_stdout_limit(
        shell(&format!(
            "printf '%{}s' oversized; kill -STOP \"$$\"",
            LIMIT + 1
        )),
        OutputMode::Capture,
        OutputMode::Capture,
        LIMIT,
    )
    .unwrap()
    .finish(TIMEOUT)
    .unwrap_err();
    assert_eq!(oversized.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        oversized.to_string(),
        "startup stdout exceeded its byte budget"
    );
    let (recovered, timed_out) = run("printf '%s' recovered; exit 7").unwrap();
    assert!(!timed_out);
    assert_eq!(recovered.status.code(), Some(7));
    assert_eq!(recovered.stdout, b"recovered");
}

/// Release every writer before joining, including if a test assertion panics.
/// The holder is a separate directly owned child, never an unknown descendant.
struct RetainedOutput {
    holder: ChildOwner,
    probe: Option<UnixStream>,
    supervisor: Option<thread::JoinHandle<()>>,
}

impl RetainedOutput {
    fn release(&mut self) -> io::Result<ExitStatus> {
        self.probe.take();
        self.holder.cleanup()
    }

    fn join(&mut self) -> thread::Result<()> {
        self.supervisor.take().unwrap().join()
    }
}

impl Drop for RetainedOutput {
    fn drop(&mut self) {
        self.probe.take();
        if self.holder.child.is_some() {
            let _ = self.holder.cleanup();
        }
        if let Some(supervisor) = self.supervisor.take() {
            let _ = supervisor.join();
        }
    }
}

#[test]
fn exited_child_with_an_owned_writer_times_out_releases_output_and_fresh_call_recovers() {
    let normal = run("printf '%s' normal; exit 17");
    let (reader, writer) = private_channel();
    reader.set_nonblocking(true).unwrap();
    let probe = writer.try_clone().unwrap();
    probe
        .set_write_timeout(Some(Duration::from_secs(1)))
        .unwrap();

    // The separately owned holder inherits only a clone of this test's output
    // socket. STOP uses no busy loop, external command, or further child.
    let (holder_stdout, _) =
        Capture::prepare(OutputMode::Discard, MAX_STDOUT_BYTES, "stdout").unwrap();
    let (holder_stderr, _) =
        Capture::prepare(OutputMode::Discard, MAX_STDERR_BYTES, "stderr").unwrap();
    let mut holder_command = shell("kill -STOP \"$$\"; exit 0");
    holder_command
        .stdout(Stdio::from(OwnedFd::from(writer.try_clone().unwrap())))
        .stderr(Stdio::null());
    let holder_child = launch(move || holder_command.spawn()).unwrap();
    let mut retained = RetainedOutput {
        holder: ChildOwner {
            child: Some(holder_child),
            stdout: holder_stdout,
            stderr: holder_stderr,
        },
        probe: Some(probe),
        supervisor: None,
    };

    let (child, stderr) = launch(move || {
        let (stderr, stderr_writer) =
            Capture::prepare(OutputMode::Capture, MAX_STDERR_BYTES, "stderr")?;
        let child = shell("printf '%s' completed; printf '%s' diagnostic >&2; exit 17")
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .stderr(stderr_writer)
            .spawn()?;
        Ok((child, stderr))
    })
    .unwrap();
    let owner = ChildOwner {
        child: Some(child),
        stdout: Capture {
            reader: Some(reader),
            bytes: Vec::new(),
            limit: MAX_STDOUT_BYTES,
            name: "stdout",
        },
        stderr,
    };
    let (finished, result) = mpsc::sync_channel(1);
    retained.supervisor = Some(thread::spawn(move || {
        let _ = finished.send(owner.finish(TIMEOUT));
    }));

    // Keep both extra writers open until after the bounded-return observation.
    // On an old blocking collector, releasing them below permits a finite red
    // result and join instead of hanging the whole integration-test process.
    let finished = result.recv_timeout(TIMEOUT + Duration::from_secs(1));
    let holder_present = retained.holder.child.as_mut().unwrap().try_wait();
    let reader_released = retained
        .probe
        .as_mut()
        .unwrap()
        .write_all(b"after collection");
    let holder_status = retained.release();
    let joined = retained.join();
    let recovered = run("printf '%s' recovered; exit 17");

    // All captured readers, both directly owned children, and the supervision
    // thread are released before checking the observations or recovery.
    let (normal, timed_out) = normal.unwrap();
    assert!(!timed_out);
    assert_eq!(normal.status.code(), Some(17));
    assert_eq!(normal.stdout, b"normal");
    assert_eq!(holder_present.unwrap(), None);
    assert_eq!(holder_status.unwrap().signal(), Some(9));
    joined.unwrap();
    let (output, timed_out) = finished
        .expect("the original five-second deadline must include output EOF")
        .unwrap();
    assert!(timed_out);
    assert_eq!(
        output.status.code(),
        Some(17),
        "preserve the original child exit"
    );
    assert_eq!(output.stdout, b"completed");
    assert_eq!(output.stderr, b"diagnostic");
    let error = reader_released.expect_err("finish retained a capture reader after returning");
    assert!(matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
    ));
    let (recovered, timed_out) = recovered.unwrap();
    assert!(!timed_out);
    assert_eq!(recovered.status.code(), Some(17));
    assert_eq!(recovered.stdout, b"recovered");
    assert!(recovered.stderr.is_empty());
}
