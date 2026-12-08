use crate::{
    CancellationSignal, DeadlineReport, DeadlineStage, ExecutionReport, ExecutorError,
    WORKER_LIMITS_EXIT_CODE, WorkerCommand, check_control, milliseconds, protocol,
    report::microseconds, response::ResponseFrame,
};
use ekdys_windows_worker::WorkerProcess;
use std::{
    io::{self, Write},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(crate) fn execute(
    command: WorkerCommand,
    program: ekdys_core::PluginProgram<'_>,
    input: &str,
    timeout: Duration,
    cancellation: &dyn CancellationSignal,
    started: Instant,
    execution: &mut ExecutionReport,
) -> Result<String, ExecutorError> {
    let deadline = started
        .checked_add(timeout)
        .filter(|_| !timeout.is_zero())
        .ok_or(ExecutorError::InvalidLimits)?;
    let mut report = DeadlineReport {
        stage: DeadlineStage::BeforePrepare,
        elapsed_ms: 0,
        spawn_started_ms: None,
        spawn_finished_ms: None,
        request_frame_bytes: 0,
        request_written: 0,
        response_received: 0,
        response_frame_bytes: None,
        response_eof: false,
        worker_exited: false,
    };
    check_control(started, deadline, cancellation, &report)?;
    if program.source.len() > protocol::MAX_SOURCE_BYTES {
        return Err(ExecutorError::SourceTooLarge);
    }
    ekdys_core::validate_json(input).map_err(|_| ExecutorError::InvalidInput)?;
    let path = Path::new(&command.program);
    if !path.is_absolute() || !command.arguments.is_empty() {
        return Err(ExecutorError::Spawn);
    }
    let frame = protocol::encode_request(program, input, protocol::InvocationMode::Call)?;
    report.request_frame_bytes = frame.len() + program.resource_bytes.len();
    execution.prepared_us = Some(microseconds(started.elapsed()));
    report.stage = DeadlineStage::BeforeSpawn;
    check_control(started, deadline, cancellation, &report)?;
    let spawn_started = started.elapsed();
    report.spawn_started_ms = Some(milliseconds(spawn_started));
    execution.spawn_started_us = Some(microseconds(spawn_started));
    let spawned = WorkerProcess::spawn(path);
    let spawn_finished = started.elapsed();
    report.spawn_finished_ms = Some(milliseconds(spawn_finished));
    execution.spawn_finished_us = Some(microseconds(spawn_finished));
    let (mut child, input, mut output) = match spawned {
        Ok(worker) => worker,
        Err(error) => {
            check_control(started, deadline, cancellation, &report)?;
            return Err(match error.kind() {
                io::ErrorKind::NotFound => ExecutorError::Spawn,
                _ => ExecutorError::LimitsUnavailable,
            });
        }
    };
    report.stage = DeadlineStage::Exchange;
    let written = AtomicUsize::new(0);
    let resource_bytes = program.resource_bytes;
    let frame = frame.as_slice();
    let written = &written;
    let result = thread::scope(|scope| {
        // The anonymous request pipe has a blocking writer. On any return
        // path, finish closes the child end before this thread is collected.
        let writer = thread::Builder::new().spawn_scoped(scope, move || {
            let mut input = input;
            for mut pending in [frame, resource_bytes] {
                while !pending.is_empty() {
                    match input.write(pending) {
                        Ok(0) => return Err(ExecutorError::WorkerExited),
                        Ok(count) => {
                            written.fetch_add(count, Ordering::Relaxed);
                            pending = &pending[count..];
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                            return Err(ExecutorError::WorkerExited);
                        }
                        Err(_) => return Err(ExecutorError::Transport),
                    }
                }
            }
            drop(input);
            Ok(started.elapsed())
        });
        let mut received = ResponseFrame::new();
        let result = (|| {
            if writer.is_err() {
                return Err(ExecutorError::Transport);
            }
            let mut exit = None;
            loop {
                let mut progressed = false;
                report.request_written = written.load(Ordering::Relaxed);
                check_control(started, deadline, cancellation, &report)?;
                if !report.response_eof {
                    let read = received.read(&mut output)?;
                    execution.response_first_byte_us = received
                        .first_byte()
                        .map(|time| microseconds(time.duration_since(started)));
                    report.response_received = received.received();
                    report.response_frame_bytes = received.length();
                    if execution.response_complete_us.is_none()
                        && report.response_frame_bytes == Some(received.received())
                    {
                        execution.response_complete_us = Some(microseconds(started.elapsed()));
                    }
                    if read == Some(0) {
                        report.response_eof = true;
                        execution.response_eof_us = Some(microseconds(started.elapsed()));
                    }
                    progressed = read.is_some();
                }
                if exit.is_none() {
                    let wait = if progressed {
                        0
                    } else {
                        milliseconds(deadline.saturating_duration_since(Instant::now())).min(1)
                            as u32
                    };
                    exit = child.service(wait).map_err(|_| ExecutorError::Transport)?;
                }
                if let Some(status) = exit {
                    report.worker_exited = true;
                    execution
                        .worker_exited_us
                        .get_or_insert_with(|| microseconds(started.elapsed()));
                    if status != 0 {
                        return Err(if status == u32::from(WORKER_LIMITS_EXIT_CODE) {
                            ExecutorError::LimitsUnavailable
                        } else {
                            ExecutorError::WorkerExited
                        });
                    }
                    if report.response_eof {
                        report.stage = DeadlineStage::ResponseValidation;
                        check_control(started, deadline, cancellation, &report)?;
                        let output =
                            protocol::decode_response(received.bytes(), &mut execution.worker)
                                .map(Zeroizing::new);
                        execution.validation_finished_us = Some(microseconds(started.elapsed()));
                        return output;
                    }
                }
            }
        })();
        let cleanup = child.finish();
        let sent = writer.ok().map(|writer| writer.join());
        cleanup.map_err(|_| ExecutorError::CleanupFailed)?;
        execution.cleanup_finished_us = Some(microseconds(started.elapsed()));
        if let Some(Ok(Ok(duration))) = sent {
            execution.request_finished_us = Some(microseconds(duration));
        } else if result.is_ok() {
            return Err(ExecutorError::Transport);
        }
        result
    });
    if matches!(result, Err(ExecutorError::CleanupFailed)) {
        return Err(ExecutorError::CleanupFailed);
    }
    report.stage = DeadlineStage::AfterCleanup;
    if let Err(error) = check_control(started, deadline, cancellation, &report) {
        return Err(match (error, result) {
            (ExecutorError::DeadlineExceeded(_), Err(ExecutorError::DeadlineExceeded(first))) => {
                ExecutorError::DeadlineExceeded(first)
            }
            (error, _) => error,
        });
    }
    result.map(|mut output| std::mem::take(&mut *output))
}
