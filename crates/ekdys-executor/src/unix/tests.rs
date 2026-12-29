use super::*;
use crate::Cancellation;
use std::{
    io::Read,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

fn exited_worker() -> (WorkerProcess, UnixStream) {
    let (socket, peer) = UnixStream::pair().unwrap();
    socket.set_nonblocking(true).unwrap();
    #[cfg(target_os = "macos")]
    let true_program = "/usr/bin/true";
    #[cfg(not(target_os = "macos"))]
    let true_program = "/bin/true";
    let child = Command::new(true_program)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut child: super::Child = child.into();
    let status = child.wait().unwrap();
    assert!(status.success());
    (
        WorkerProcess {
            child: Some(child),
            socket: Some(socket),
        },
        peer,
    )
}

fn report(request_frame_bytes: usize) -> DeadlineReport {
    DeadlineReport {
        stage: DeadlineStage::Exchange,
        elapsed_ms: 0,
        spawn_started_ms: None,
        spawn_finished_ms: None,
        request_frame_bytes,
        request_written: 0,
        response_received: 0,
        response_frame_bytes: None,
        response_eof: false,
        worker_exited: false,
    }
}

#[test]
fn successful_child_exit_does_not_substitute_for_response_eof_and_fresh_exchange_recovers() {
    let request = b"bounded synthetic request";
    // A competing reaper is a contract violation. Observe it as cleanup failure
    // and retire the stale owner, never turning an unknown PID into a kill target.
    let (socket, peer) = UnixStream::pair().unwrap();
    let child = Command::new(if cfg!(target_os = "macos") {
        "/usr/bin/true"
    } else {
        "/bin/true"
    })
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    let pid = nix::unistd::Pid::from_raw(child.id() as i32);
    let mut lost = WorkerProcess {
        child: Some(child.into()),
        socket: Some(socket),
    };
    assert!(matches!(
        nix::sys::wait::waitpid(pid, None).unwrap(),
        nix::sys::wait::WaitStatus::Exited(_, 0)
    ));
    assert_eq!(lost.cleanup(), Err(ExecutorError::CleanupFailed));
    assert!(lost.child.is_none() && lost.socket.is_none());
    drop(peer);

    let (mut worker, peer) = exited_worker();
    let started = Instant::now();
    let mut pending = report(request.len());
    let mut pending_execution = ExecutionReport::default();
    // The test owns this peer. Its open write end deliberately withholds EOF
    // after the direct child has already exited successfully; no descendant
    // or inherited descriptor is needed to exercise the independent boundary.
    let result = worker.exchange(
        (request, "".into()),
        started,
        started + Duration::from_millis(80),
        &Cancellation::default(),
        &mut pending,
        &mut pending_execution,
    );
    let cleanup = worker.cleanup();
    let released = worker.child.is_none() && worker.socket.is_none();
    drop(peer);

    let (mut fresh, mut peer) = exited_worker();
    let response = protocol::Response::success("null".into()).unwrap();
    let expected_frame = protocol::encode(&response).unwrap();
    let responder = thread::spawn(move || {
        let mut observed = Vec::new();
        let received = peer.read_to_end(&mut observed);
        let sent = protocol::write_response(&mut peer, &response);
        (observed, received, sent)
    });
    let started = Instant::now();
    let mut recovered_report = report(request.len());
    let mut recovered_execution = ExecutionReport::default();
    let recovered = fresh.exchange(
        (request, "".into()),
        started,
        started + Duration::from_secs(2),
        &Cancellation::default(),
        &mut recovered_report,
        &mut recovered_execution,
    );
    let recovered_cleanup = fresh.cleanup();
    let recovered_released = fresh.child.is_none() && fresh.socket.is_none();
    // Closing the owned channel before joining also releases the responder if
    // the exchange failed before completing its request write/half-close.
    let (observed_request, received, sent) = responder.join().unwrap();

    cleanup.unwrap();
    assert!(released);
    let ExecutorError::DeadlineExceeded(observed) = result.unwrap_err() else {
        panic!("successful child exit incorrectly replaced the response EOF boundary");
    };
    assert_eq!(observed.stage, DeadlineStage::Exchange);
    assert!(observed.elapsed_ms >= 80);
    assert!(observed.worker_exited);
    assert!(!observed.response_eof);
    assert_eq!(observed.request_written, request.len());
    assert_eq!(observed.response_received, 0);
    assert_eq!(observed.response_frame_bytes, None);
    assert!(pending_execution.worker_exited_us.is_some());
    assert_eq!(pending_execution.response_eof_us, None);
    assert_eq!(pending_execution.response_first_byte_us, None);
    assert_eq!(pending_execution.response_complete_us, None);
    assert_eq!(pending_execution.validation_finished_us, None);
    assert!(pending_execution.idle_wait_count > 0);
    received.unwrap();
    sent.unwrap();
    assert_eq!(observed_request, request);
    assert_eq!(recovered.unwrap(), "null");
    assert!(recovered_report.worker_exited);
    assert!(recovered_report.response_eof);
    assert_eq!(recovered_report.request_written, request.len());
    assert_eq!(recovered_report.response_received, expected_frame.len());
    assert!(recovered_execution.worker_exited_us.is_some());
    assert!(recovered_execution.response_eof_us.is_some());
    assert!(recovered_execution.response_complete_us.is_some());
    assert!(recovered_execution.validation_finished_us.is_some());
    recovered_cleanup.unwrap();
    assert!(recovered_released);
}

#[test]
fn a_deadline_before_spawn_reports_elapsed_time_without_claiming_a_child() {
    let now = Instant::now();
    let started = now - Duration::from_millis(20);
    let deadline = now - Duration::from_millis(10);
    let mut report = DeadlineReport {
        stage: DeadlineStage::BeforeSpawn,
        elapsed_ms: 0,
        spawn_started_ms: None,
        spawn_finished_ms: None,
        request_frame_bytes: 80,
        request_written: 0,
        response_received: 0,
        response_frame_bytes: None,
        response_eof: false,
        worker_exited: false,
    };
    let cancellation = Cancellation::default();
    let error = check_control(started, deadline, &cancellation, &report).unwrap_err();
    let ExecutorError::DeadlineExceeded(observed) = error else {
        panic!("deadline report missing: {error:?}");
    };
    assert_eq!(observed.stage, DeadlineStage::BeforeSpawn);
    assert!(observed.elapsed_ms >= 20);
    let serialized = serde_json::to_value(observed).unwrap();
    assert!(serialized["spawn_started_ms"].is_null());
    assert!(serialized["spawn_finished_ms"].is_null());
    assert_eq!(observed.request_written, 0);

    // A later final checkpoint must not mutate the first returned report.
    report.stage = DeadlineStage::AfterCleanup;
    let later = check_control(started, deadline, &cancellation, &report).unwrap_err();
    assert_ne!(error, later);
    assert_eq!(error, ExecutorError::DeadlineExceeded(observed));
    cancellation.cancel();
    assert_eq!(
        check_control(started, deadline, &cancellation, &report),
        Err(ExecutorError::Cancelled)
    );
}

#[test]
fn borrowed_stop_flags_and_deadlines_cancel_live_transport_then_a_new_exchange_recovers() {
    let request = protocol::encode_request(
        "function handle(input) { return input; }".into(),
        "null",
        protocol::InvocationMode::Call,
    )
    .unwrap();
    for cancel_from_peer in [true, false] {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        // The live direct child exercises actual termination/reaping. The
        // test-owned peer exercises the framed transport; it is not QuickJS.
        let child = Command::new("/bin/sleep")
            .arg("10")
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut worker = WorkerProcess {
            child: Some(child.into()),
            socket: Some(socket),
        };
        let cancelled = AtomicBool::new(false);
        let started = Instant::now();
        let request_deadline = started
            + if cancel_from_peer {
                Duration::from_secs(2)
            } else {
                Duration::from_millis(80)
            };
        let mut observed = report(request.len());
        let mut execution = ExecutionReport::default();
        let (result, cleanup, received) = thread::scope(|scope| {
            let receiver = scope.spawn(|| {
                let mut bytes = Vec::new();
                let received = peer.read_to_end(&mut bytes);
                if cancel_from_peer {
                    cancelled.store(true, Ordering::Release);
                }
                (received, bytes)
            });
            // These are caller-owned values borrowed by a read-only observer;
            // the executor allocates no cancellation Arc or watcher thread.
            let stop = || cancelled.load(Ordering::Acquire) || Instant::now() >= request_deadline;
            let result = worker.exchange(
                (&request, "".into()),
                started,
                started + Duration::from_secs(1),
                &stop,
                &mut observed,
                &mut execution,
            );
            let cleanup = worker.cleanup();
            (result, cleanup, receiver.join().unwrap())
        });
        cleanup.unwrap();
        received.0.unwrap();
        assert_eq!(received.1.as_slice(), request.as_slice());
        assert_eq!(result, Err(ExecutorError::Cancelled));
        assert_eq!(cancelled.load(Ordering::Acquire), cancel_from_peer);
        assert_eq!(observed.request_written, request.len());
        assert!(execution.idle_wait_count > 0 || cancel_from_peer);
        assert!(worker.child.is_none() && worker.socket.is_none());
    }

    let (mut fresh, mut peer) = exited_worker();
    let response = protocol::Response::success("{\"recovered\":true}".into()).unwrap();
    let responder = thread::spawn(move || {
        let mut bytes = Vec::new();
        let received = peer.read_to_end(&mut bytes);
        let sent = protocol::write_response(&mut peer, &response);
        (received, sent, bytes)
    });
    let started = Instant::now();
    let mut recovered_report = report(request.len());
    let mut execution = ExecutionReport::default();
    let result = fresh.exchange(
        (&request, "".into()),
        started,
        started + Duration::from_secs(2),
        &|| false,
        &mut recovered_report,
        &mut execution,
    );
    let cleanup = fresh.cleanup();
    let (received, sent, bytes) = responder.join().unwrap();
    cleanup.unwrap();
    received.unwrap();
    sent.unwrap();
    assert_eq!(bytes.as_slice(), request.as_slice());
    assert_eq!(result.unwrap(), "{\"recovered\":true}");
    assert!(recovered_report.worker_exited && recovered_report.response_eof);
    assert!(fresh.child.is_none() && fresh.socket.is_none());
}

#[test]
fn a_borrowed_pre_cancelled_request_refuses_before_spawn_and_beats_an_expired_deadline() {
    let stopped = AtomicBool::new(true);
    let stop = || stopped.load(Ordering::Acquire);
    let mut execution = ExecutionReport::default();
    let result = crate::execute(
        WorkerCommand::new(""),
        "function handle(input) { return input; }",
        "null",
        Duration::from_secs(1),
        &stop,
        &mut execution,
    );
    assert_eq!(result, Err(ExecutorError::Cancelled));
    assert_eq!(execution.prepared_us, None);
    assert_eq!(execution.spawn_started_us, None);
    assert_eq!(execution.spawn_finished_us, None);
    assert_eq!(execution.cleanup_finished_us, None);
    let now = Instant::now();
    assert_eq!(
        check_control(
            now - Duration::from_millis(20),
            now - Duration::from_millis(10),
            &stop,
            &report(0),
        ),
        Err(ExecutorError::Cancelled)
    );
}

#[test]
fn diagnostic_milliseconds_round_down_and_saturate_without_overflow() {
    assert_eq!(milliseconds(Duration::from_nanos(999_999)), 0);
    assert_eq!(milliseconds(Duration::from_nanos(1_999_999)), 1);
    assert_eq!(milliseconds(Duration::from_millis(u64::MAX)), u64::MAX);
    assert_eq!(milliseconds(Duration::MAX), u64::MAX);
}

#[test]
fn response_eof_from_a_living_child_preserves_cancellation_deadline_and_cleanup() {
    use std::{cell::Cell, sync::Arc};
    for cancel in [true, false] {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        let child = Command::new("/bin/sleep")
            .arg("10")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut worker = WorkerProcess {
            child: Some(child.into()),
            socket: Some(socket),
        };
        let request = b"synthetic request";
        let written = Arc::new(AtomicBool::new(false));
        let peer_written = written.clone();
        let responder = thread::spawn(move || {
            let mut received = Vec::new();
            peer.read_to_end(&mut received).unwrap();
            protocol::write_response(
                &mut peer,
                &protocol::Response::success("null".into()).unwrap(),
            )
            .unwrap();
            peer.shutdown(Shutdown::Write).unwrap();
            peer_written.store(true, Ordering::Release);
            assert_eq!(received, request);
        });
        let started = Instant::now();
        let ready_since = Cell::new(None);
        let stop = || {
            if !cancel || !written.load(Ordering::Acquire) {
                return false;
            }
            let ready = ready_since.get().unwrap_or_else(|| {
                let now = Instant::now();
                ready_since.set(Some(now));
                now
            });
            ready.elapsed() >= Duration::from_millis(100)
        };
        let mut observed = report(request.len());
        let result = worker.exchange(
            (request, "".into()),
            started,
            started + Duration::from_secs(1),
            &stop,
            &mut observed,
            &mut ExecutionReport::default(),
        );
        worker.cleanup().unwrap();
        responder.join().unwrap();
        assert!(!observed.worker_exited);
        assert!(worker.child.is_none() && worker.socket.is_none());
        if cancel {
            assert_eq!(result, Err(ExecutorError::Cancelled));
        } else {
            assert!(observed.response_eof);
            assert!(matches!(result, Err(ExecutorError::DeadlineExceeded(_))));
        }
    }
}

#[test]
fn complete_response_and_eof_still_wait_for_the_owned_child_successful_exit() {
    let (socket, mut peer) = UnixStream::pair().unwrap();
    socket.set_nonblocking(true).unwrap();
    let child = Command::new("/bin/sleep")
        .arg("0.1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut worker = WorkerProcess {
        child: Some(child.into()),
        socket: Some(socket),
    };
    let request = b"synthetic finite successful request";
    let responder = thread::spawn(move || {
        let mut received = Vec::new();
        peer.read_to_end(&mut received).unwrap();
        protocol::write_response(
            &mut peer,
            &protocol::Response::success("null".into()).unwrap(),
        )
        .unwrap();
        assert_eq!(received, request);
    });
    let started = Instant::now();
    let mut observed = report(request.len());
    let mut execution = ExecutionReport::default();
    let result = worker.exchange(
        (request, "".into()),
        started,
        started + Duration::from_secs(1),
        &|| false,
        &mut observed,
        &mut execution,
    );
    worker.cleanup().unwrap();
    responder.join().unwrap();
    assert_eq!(result.unwrap(), "null");
    assert!(observed.response_eof && observed.worker_exited);
    assert!(execution.response_eof_us.unwrap() <= execution.worker_exited_us.unwrap());
    assert!(worker.child.is_none() && worker.socket.is_none());
}
