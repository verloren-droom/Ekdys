use crate::{
    CancellationSignal, DeadlineReport, DeadlineStage, ExecutionReport, ExecutorError,
    WorkerCommand, protocol, report::microseconds,
};
use nix::errno::Errno;
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
use nix::poll::{PollFd, PollFlags};
#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
use nix::poll::{PollTimeout, poll};
#[cfg(target_os = "linux")]
use nix::{poll::ppoll, sys::time::TimeSpec};
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
use std::os::fd::AsFd;
use std::{
    io::{ErrorKind, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

mod child;
pub(crate) mod interactive;
mod launch;
mod response;
use child::Child;

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd"
))]
mod kqueue_readiness;
#[cfg(target_os = "linux")]
mod linux_exit_readiness;
#[cfg(target_os = "linux")]
use linux_exit_readiness as exit_readiness;

pub(crate) fn execute(
    command: WorkerCommand,
    program: ekdys_core::PluginProgram<'_>,
    input: &str,
    timeout: Duration,
    cancellation: &dyn CancellationSignal,
    started: Instant,
    execution: &mut ExecutionReport,
) -> Result<String, ExecutorError> {
    if timeout.is_zero() {
        return Err(ExecutorError::InvalidLimits);
    }
    let deadline = started
        .checked_add(timeout)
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
    // Reject oversized inputs before encoding or creating OS resources.
    if program.source.len() > protocol::MAX_SOURCE_BYTES {
        return Err(ExecutorError::SourceTooLarge);
    }
    ekdys_core::validate_json(input).map_err(|_| ExecutorError::InvalidInput)?;
    let frame = protocol::encode_request(program, input, protocol::InvocationMode::Call)?;
    execution.prepared_us = Some(microseconds(started.elapsed()));
    report.request_frame_bytes = frame.len() + program.resource_bytes.len();
    report.stage = DeadlineStage::BeforeSpawn;
    let mut worker = launch::start(
        command,
        started,
        deadline,
        cancellation,
        &mut report,
        execution,
        UnixStream::pair,
    )?;
    report.stage = DeadlineStage::Exchange;
    let result = worker
        .exchange(
            (&frame, program.resource_bytes),
            started,
            deadline,
            cancellation,
            &mut report,
            execution,
        )
        // The parsed response still belongs to this executor until cleanup and
        // final control checks permit delivery. Rejected output must be cleared.
        .map(Zeroizing::new);
    drop(frame);
    worker.cleanup()?;
    execution.cleanup_finished_us = Some(microseconds(started.elapsed()));
    report.stage = DeadlineStage::AfterCleanup;
    if let Err(error) = check_control(started, deadline, cancellation, &report) {
        // Cleanup can cross the deadline too. Preserve the first observation,
        // while cancellation and cleanup failures retain their original priority.
        return Err(match (error, result) {
            (ExecutorError::DeadlineExceeded(_), Err(ExecutorError::DeadlineExceeded(first))) => {
                ExecutorError::DeadlineExceeded(first)
            }
            (error, _) => error,
        });
    }
    result.map(|mut output| std::mem::take(&mut *output))
}

fn check_control(
    started: Instant,
    deadline: Instant,
    cancellation: &dyn CancellationSignal,
    report: &DeadlineReport,
) -> Result<(), ExecutorError> {
    if cancellation.is_cancelled() {
        return Err(ExecutorError::Cancelled);
    }
    let now = Instant::now();
    if now >= deadline {
        let mut observed = *report;
        observed.elapsed_ms = milliseconds(now.duration_since(started));
        return Err(ExecutorError::DeadlineExceeded(observed));
    }
    Ok(())
}

fn milliseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Own the direct child and parent channel through explicit cleanup and unwind.
struct WorkerProcess {
    child: Option<Child>,
    socket: Option<UnixStream>,
}

impl WorkerProcess {
    fn exchange(
        &mut self,
        (request, resource_bytes): (&[u8], &[u8]),
        started: Instant,
        deadline: Instant,
        cancellation: &dyn CancellationSignal,
        report: &mut DeadlineReport,
        execution: &mut ExecutionReport,
    ) -> Result<String, ExecutorError> {
        let mut socket = self.socket.as_ref().ok_or(ExecutorError::Transport)?;
        let child = self.child.as_mut().ok_or(ExecutorError::WorkerExited)?;
        check_control(started, deadline, cancellation, report)?;
        let mut shut_write = false;
        let request_len = request.len() + resource_bytes.len();
        let mut received = response::ResponseFrame::new();
        #[cfg(target_os = "linux")]
        let exit_readiness = exit_readiness::ExitReadiness::new(child)?;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "netbsd",
            target_os = "openbsd"
        ))]
        let mut readiness = {
            #[cfg(target_os = "macos")]
            {
                // Darwin kqueues are not inherited across fork, and our raw
                // worker spawn also defaults to denying undesignated FDs. Do
                // not reacquire launch admission while exchanging with a child.
                kqueue_readiness::Readiness::new(child, socket)?
            }
            #[cfg(not(target_os = "macos"))]
            {
                crate::launch::with_descriptor_setup(
                    Some(deadline),
                    || check_control(started, deadline, cancellation, report),
                    ExecutorError::Transport,
                    || kqueue_readiness::Readiness::new(child, socket),
                )?
            }
        };
        loop {
            check_control(started, deadline, cancellation, report)?;
            let status = child.try_wait().map_err(|_| ExecutorError::Transport)?;
            report.worker_exited = status.is_some();
            if status.is_some() && execution.worker_exited_us.is_none() {
                execution.worker_exited_us = Some(microseconds(started.elapsed()));
            }
            if status.is_some_and(|status| {
                status.code() == Some(i32::from(crate::WORKER_LIMITS_EXIT_CODE))
            }) {
                return Err(ExecutorError::LimitsUnavailable);
            }
            if status.is_some_and(|status| !status.success()) {
                return Err(ExecutorError::WorkerExited);
            }
            let mut progress = false;
            if report.request_written < request_len {
                let written = report.request_written;
                let pending = if written < request.len() {
                    &request[written..]
                } else {
                    &resource_bytes[written - request.len()..]
                };
                match socket.write(pending) {
                    Ok(0) => return Err(ExecutorError::WorkerExited),
                    Ok(count) => {
                        report.request_written += count;
                        progress = true;
                    }
                    Err(error)
                        if error.kind() == ErrorKind::WouldBlock
                            || error.kind() == ErrorKind::Interrupted => {}
                    Err(error)
                        if error.kind() == ErrorKind::BrokenPipe
                            || error.kind() == ErrorKind::ConnectionReset =>
                    {
                        return Err(ExecutorError::WorkerExited);
                    }
                    Err(_) => return Err(ExecutorError::Transport),
                }
            }
            if report.request_written == request_len && !shut_write {
                socket
                    .shutdown(Shutdown::Write)
                    .map_err(|_| ExecutorError::Transport)?;
                shut_write = true;
                execution.request_finished_us = Some(microseconds(started.elapsed()));
            }
            if !report.response_eof {
                let read = received.read(&mut socket);
                if execution.response_first_byte_us.is_none() {
                    execution.response_first_byte_us = received
                        .first_byte()
                        .map(|observed| microseconds(observed.duration_since(started)));
                }
                match read? {
                    Some(0) => {
                        report.response_eof = true;
                        execution.response_eof_us = Some(microseconds(started.elapsed()));
                        progress = true;
                    }
                    Some(_) => {
                        report.response_received = received.received();
                        report.response_frame_bytes = received.length();
                        if execution.response_complete_us.is_none()
                            && report.response_frame_bytes == Some(received.received())
                        {
                            execution.response_complete_us = Some(microseconds(started.elapsed()));
                        }
                        progress = true;
                    }
                    None => {}
                }
            }
            if report.response_eof && report.worker_exited {
                if report.request_written != request_len {
                    return Err(ExecutorError::WorkerExited);
                }
                report.stage = DeadlineStage::ResponseValidation;
                check_control(started, deadline, cancellation, report)?;
                let result = protocol::decode_response(received.bytes(), &mut execution.worker);
                execution.validation_finished_us = Some(microseconds(started.elapsed()));
                return result;
            }
            if !progress {
                let wait_started = Instant::now();
                let timeout = deadline
                    .saturating_duration_since(wait_started)
                    .min(Duration::from_millis(1));
                #[cfg(any(
                    target_os = "macos",
                    target_os = "ios",
                    target_os = "freebsd",
                    target_os = "dragonfly",
                    target_os = "netbsd",
                    target_os = "openbsd"
                ))]
                {
                    readiness.wait(
                        report.request_written < request_len,
                        !report.response_eof,
                        timeout,
                    )?;
                }
                #[cfg(target_os = "linux")]
                if report.response_eof && !report.worker_exited {
                    exit_readiness.wait(timeout)?;
                } else {
                    wait_for_io(
                        socket,
                        report.request_written < request_len,
                        !report.response_eof,
                        timeout,
                    )?;
                }
                #[cfg(not(any(
                    target_os = "linux",
                    target_os = "macos",
                    target_os = "ios",
                    target_os = "freebsd",
                    target_os = "dragonfly",
                    target_os = "netbsd",
                    target_os = "openbsd"
                )))]
                wait_for_io(
                    socket,
                    report.request_written < request_len,
                    !report.response_eof,
                    timeout,
                )?;
                execution.idle_wait_count = execution.idle_wait_count.saturating_add(1);
                execution.idle_wait_us = execution
                    .idle_wait_us
                    .saturating_add(microseconds(wait_started.elapsed()));
            }
        }
    }

    fn cleanup(&mut self) -> Result<(), ExecutorError> {
        // Close the channel first, including partial requests/results.
        self.socket.take();
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        match child.try_wait() {
            Ok(Some(_)) => {}
            Err(error) => {
                // A failed wait does not prove this PID is still ours. ECHILD
                // permanently retires the owner; never signal it during Drop.
                if error.raw_os_error() == Some(Errno::ECHILD as i32) {
                    self.child.take();
                }
                return Err(ExecutorError::CleanupFailed);
            }
            Ok(None) => {
                // A process may exit between try_wait and kill. A successful
                // wait still proves this owned direct child has been reaped.
                match child.kill() {
                    Ok(()) => {
                        child.wait().map_err(|_| ExecutorError::CleanupFailed)?;
                    }
                    Err(_) => match child.try_wait() {
                        Ok(Some(_)) => {}
                        _ => return Err(ExecutorError::CleanupFailed),
                    },
                }
            }
        }
        self.child.take();
        Ok(())
    }
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
fn wait_for_io(
    socket: &UnixStream,
    request_pending: bool,
    response_pending: bool,
    timeout: Duration,
) -> Result<(), ExecutorError> {
    // HUP can remain ready even without a read interest. Platforms without
    // process-exit readiness use bounded sleep after EOF, also for a blocked write.
    if !response_pending {
        std::thread::sleep(timeout);
        return Ok(());
    }
    let mut events = PollFlags::POLLIN;
    if request_pending {
        events |= PollFlags::POLLOUT;
    }
    let mut descriptors = [PollFd::new(socket.as_fd(), events)];
    // Retain socket readiness even during the final fractional millisecond.
    // An unconditional sleep there delays already available output and cannot
    // wake for a worker failure. ppoll needs neither rounding nor a timer FD.
    #[cfg(target_os = "linux")]
    let ready = ppoll(&mut descriptors, Some(TimeSpec::from(timeout)), None);
    #[cfg(not(target_os = "linux"))]
    let ready = {
        // Other Unix poll adapters have millisecond precision. Preserve their
        // bounded sub-ms fallback rather than spin on zero or extend the budget.
        if timeout < Duration::from_millis(1) {
            std::thread::sleep(timeout);
            return Ok(());
        }
        let timeout = PollTimeout::try_from(timeout).map_err(|_| ExecutorError::Transport)?;
        poll(&mut descriptors, timeout)
    };
    match ready {
        Ok(_) => {
            let ready = descriptors[0].revents().ok_or(ExecutorError::Transport)?;
            if ready.contains(PollFlags::POLLNVAL) {
                return Err(ExecutorError::Transport);
            }
            // HUP/ERR must return to the existing read/write/exit checks so
            // buffered bytes and the original error ordering are preserved.
            Ok(())
        }
        Err(Errno::EINTR) => Ok(()),
        Err(_) => Err(ExecutorError::Transport),
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        // Unwinding must not panic; normal paths report cleanup failures.
        let _ = self.cleanup();
    }
}

#[cfg(test)]
mod tests;
