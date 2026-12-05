use super::*;
use ekdys_executor::DeadlineStage;

#[test]
fn only_a_host_deadline_preserves_its_owned_progress() {
    let report = DeadlineReport {
        stage: DeadlineStage::Exchange,
        elapsed_ms: 1_000,
        spawn_started_ms: Some(5),
        spawn_finished_ms: Some(8),
        request_frame_bytes: 100,
        request_written: 80,
        response_received: 4,
        response_frame_bytes: Some(40),
        response_eof: false,
        worker_exited: false,
    };
    let error = CallError::from(ExecutorError::DeadlineExceeded(report));
    assert_eq!(error.code(), "worker_deadline_exceeded");
    assert_eq!(error.to_string(), "worker_deadline_exceeded");
    assert_eq!(error.deadline_report(), Some(report));
    for original in [
        ExecutorError::Spawn,
        ExecutorError::WorkerExited,
        ExecutorError::Cancelled,
        ExecutorError::CleanupFailed,
        ExecutorError::Runtime("deadline_exceeded"),
    ] {
        let next = CallError::from(original);
        assert_eq!(next.code(), original.code());
        assert_eq!(next.deadline_report(), None);
    }
    let code_only = CallError::from(error.code());
    assert_eq!(code_only.deadline_report(), None);
    assert_eq!(error.deadline_report(), Some(report));
}

#[test]
fn call_diagnostics_preserve_bounded_progress_and_report_write_failures_before_recovery() {
    struct Output {
        bytes: Vec<u8>,
        remaining: usize,
        fail_flush: bool,
        flushed: bool,
    }
    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.remaining == 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let count = bytes.len().min(self.remaining);
            self.bytes.extend_from_slice(&bytes[..count]);
            self.remaining -= count;
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.flushed = true;
            if self.fail_flush {
                Err(io::ErrorKind::BrokenPipe.into())
            } else {
                Ok(())
            }
        }
    }
    let output = |remaining, fail_flush| Output {
        bytes: Vec::new(),
        remaining,
        fail_flush,
        flushed: false,
    };
    let report = DeadlineReport {
        stage: DeadlineStage::AfterCleanup,
        elapsed_ms: u64::MAX,
        spawn_started_ms: Some(u64::MAX),
        spawn_finished_ms: Some(u64::MAX),
        request_frame_bytes: usize::MAX,
        request_written: usize::MAX,
        response_received: usize::MAX,
        response_frame_bytes: Some(usize::MAX),
        response_eof: true,
        worker_exited: true,
    };
    let error = CallError::from(ExecutorError::DeadlineExceeded(report));
    let mut normal = output(usize::MAX, false);
    CallError::from("plugin_disabled")
        .write_diagnostic(&mut normal)
        .unwrap();
    assert_eq!(normal.bytes, b"plugin_disabled\n");
    assert!(normal.flushed);

    let expected = format!(
        "worker_deadline_exceeded\nworker_deadline {}\n",
        serde_json::to_string(&report).unwrap()
    );
    let mut complete = output(usize::MAX, false);
    error.write_diagnostic(&mut complete).unwrap();
    assert_eq!(complete.bytes, expected.as_bytes());
    assert!(complete.bytes.len() <= 1_024);
    assert!(complete.flushed);
    for limit in [0, 5, 24, 40, expected.len() - 1] {
        let mut broken = output(limit, false);
        assert_eq!(
            error.write_diagnostic(&mut broken).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(broken.bytes, expected.as_bytes()[..limit]);
        assert!(!broken.flushed);
    }
    let mut broken_flush = output(usize::MAX, true);
    assert_eq!(
        error
            .write_diagnostic(&mut broken_flush)
            .unwrap_err()
            .kind(),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(broken_flush.bytes, expected.as_bytes());
    assert!(broken_flush.flushed);
    let mut recovered = output(usize::MAX, false);
    CallError::from(ExecutorError::Runtime("deadline_exceeded"))
        .write_diagnostic(&mut recovered)
        .unwrap();
    assert_eq!(recovered.bytes, b"deadline_exceeded\n");
    assert!(recovered.flushed);
    for original in [
        ExecutorError::Cancelled,
        ExecutorError::CleanupFailed,
        ExecutorError::Protocol,
        ExecutorError::WorkerExited,
        ExecutorError::Runtime("deadline_exceeded"),
    ] {
        let error = CallError::from(original);
        assert_eq!(error.code(), original.code());
        assert_eq!(error.deadline_report(), None);
        let mut next = output(usize::MAX, false);
        error.write_diagnostic(&mut next).unwrap();
        assert_eq!(next.bytes, format!("{}\n", original.code()).as_bytes());
        assert!(next.flushed);
    }
    assert_eq!(CallError::from(error.code()).deadline_report(), None);
    assert_eq!(error.deadline_report(), Some(report));
}
