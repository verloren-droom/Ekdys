//! One fresh computation owner, one host request, one continuation and final EOF.
use super::*;
use crate::{InteractionCause, InteractionFailure, InteractionStage as Stage};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use std::{
    io::{IoSlice, Read},
    os::fd::AsFd,
};

pub(crate) fn execute(
    command: WorkerCommand,
    program: ekdys_core::PluginProgram<'_>,
    input: &str,
    deadline: Instant,
    cancellation: &dyn CancellationSignal,
    execution: &mut ExecutionReport,
    exchange: impl FnOnce(&str) -> Result<String, &'static str>,
) -> Result<String, &'static str> {
    *execution = ExecutionReport::default();
    let mut stage = Stage::Prepare;
    let result = run(
        command,
        program,
        input,
        deadline,
        cancellation,
        (execution, &mut stage),
        exchange,
    );
    if let Err(code) = result {
        execution
            .interaction_failure
            .get_or_insert(InteractionFailure {
                cause: InteractionCause::new(stage, code),
                prior: None,
                worker: execution.worker,
            });
    }
    result
}

fn run(
    command: WorkerCommand,
    program: ekdys_core::PluginProgram<'_>,
    input: &str,
    deadline: Instant,
    cancellation: &dyn CancellationSignal,
    (execution, stage): (&mut ExecutionReport, &mut Stage),
    exchange: impl FnOnce(&str) -> Result<String, &'static str>,
) -> Result<String, &'static str> {
    let started = Instant::now();
    let mut report = DeadlineReport::before_prepare();
    let phase = deadline.min(started + Duration::from_secs(1));
    check_control(started, phase, cancellation, &report).map_err(ExecutorError::code)?;
    if program.source.len() > protocol::MAX_SOURCE_BYTES {
        return Err(ExecutorError::SourceTooLarge.code());
    }
    ekdys_core::validate_json(input).map_err(|_| ExecutorError::InvalidInput.code())?;
    let frame = protocol::encode_request(program, input, protocol::InvocationMode::Interactive)
        .map_err(ExecutorError::code)?;
    report.request_frame_bytes = frame.len();
    execution.prepared_us = Some(microseconds(started.elapsed()));
    *stage = Stage::Spawn;
    let mut worker = launch::start(
        command,
        started,
        phase,
        cancellation,
        &mut report,
        execution,
        UnixStream::pair,
    )
    .map_err(ExecutorError::code)?;
    let result = (|| {
        let mut channel = worker.socket.as_ref().ok_or("worker_transport")?;
        let check = |limit| {
            check_control(started, limit, cancellation, &report).map_err(ExecutorError::code)
        };
        *stage = Stage::RequestWrite;
        write(&mut channel, &mut [IoSlice::new(&frame)], phase, &check)?;
        drop(frame);
        *stage = Stage::RequestRead;
        let request = read(&mut channel, phase, &check, program)?;
        *stage = Stage::RequestValidation;
        let interacted = request.get(4) == Some(&protocol::INTERACTION);
        let (final_frame, phase) = if interacted {
            let text = protocol::interaction_text(&request[4..]).map_err(ExecutorError::code)?;
            let remaining = phase
                .checked_duration_since(Instant::now())
                .ok_or("worker_deadline_exceeded")?;
            check(deadline)?;
            *stage = Stage::HostExchange;
            let reply = Zeroizing::new(exchange(text)?);
            drop(request);
            *stage = Stage::ReplyWrite;
            check(deadline)?;
            let header = protocol::interaction_header(&reply).map_err(ExecutorError::code)?;
            let phase = deadline.min(Instant::now() + remaining);
            write(
                &mut channel,
                &mut [IoSlice::new(&header), IoSlice::new(reply.as_bytes())],
                phase,
                &check,
            )?;
            drop(reply);
            if program.resources.is_empty() {
                channel
                    .shutdown(Shutdown::Write)
                    .map_err(|_| "worker_transport")?;
            }
            *stage = Stage::ResponseRead;
            let final_frame = read(&mut channel, phase, &check, program)?;
            (final_frame, phase)
        } else {
            // A worker can fail before asking the Host for anything. Its
            // terminal response still needs EOF, successful exit and cleanup.
            (request, phase)
        };
        *stage = Stage::ResponseEof;
        // A completed frame is insufficient: reject trailing data and wait for
        // successful termination of the same owned child before any delivery.
        #[cfg(target_os = "linux")]
        let exit =
            exit_readiness::ExitReadiness::new(worker.child.as_mut().ok_or("worker_exited")?)
                .map_err(ExecutorError::code)?;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "netbsd",
            target_os = "openbsd"
        ))]
        let mut exit = {
            let child = worker.child.as_mut().ok_or("worker_exited")?;
            #[cfg(target_os = "macos")]
            {
                kqueue_readiness::Readiness::new(child)
            }
            #[cfg(not(target_os = "macos"))]
            {
                crate::launch::with_descriptor_setup(
                    Some(phase),
                    || check_control(started, phase, cancellation, &report),
                    ExecutorError::Transport,
                    || kqueue_readiness::Readiness::new(child),
                )
            }
        }
        .map_err(ExecutorError::code)?;
        loop {
            check(phase)?;
            match channel.read(&mut [0; 1]) {
                Ok(0) => break,
                Ok(_) => return Err("worker_protocol"),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                    wait(channel, false, phase)?
                }
                Err(_) => return Err("worker_transport"),
            }
        }
        worker.socket.take();
        execution.response_eof_us = Some(microseconds(started.elapsed()));
        *stage = Stage::WorkerExit;
        loop {
            check(phase)?;
            match worker
                .child
                .as_mut()
                .ok_or("worker_exited")?
                .try_wait()
                .map_err(|_| "worker_transport")?
            {
                Some(status) if status.success() => break,
                Some(status)
                    if status.code() == Some(i32::from(crate::WORKER_LIMITS_EXIT_CODE)) =>
                {
                    return Err("worker_limits_unavailable");
                }
                Some(_) => return Err("worker_exited"),
                None => {
                    // The original exit adapter observes this same direct PID.
                    #[cfg(target_os = "linux")]
                    let _ = exit
                        .wait(
                            phase
                                .saturating_duration_since(Instant::now())
                                .min(Duration::from_millis(1)),
                        )
                        .map_err(ExecutorError::code)?;
                    #[cfg(any(
                        target_os = "macos",
                        target_os = "ios",
                        target_os = "freebsd",
                        target_os = "dragonfly",
                        target_os = "netbsd",
                        target_os = "openbsd"
                    ))]
                    let _ = exit
                        .wait(
                            None,
                            false,
                            false,
                            phase
                                .saturating_duration_since(Instant::now())
                                .min(Duration::from_millis(1)),
                        )
                        .map_err(ExecutorError::code)?;
                    #[cfg(not(any(
                        target_os = "linux",
                        target_os = "macos",
                        target_os = "ios",
                        target_os = "freebsd",
                        target_os = "dragonfly",
                        target_os = "netbsd",
                        target_os = "openbsd"
                    )))]
                    std::thread::sleep(
                        phase
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(1)),
                    );
                }
            }
        }
        execution.worker_exited_us = Some(microseconds(started.elapsed()));
        *stage = if interacted {
            Stage::ResponseValidation
        } else {
            Stage::RequestValidation
        };
        let result = protocol::decode_response(&final_frame, &mut execution.worker)
            .map_err(ExecutorError::code);
        execution.validation_finished_us = Some(microseconds(started.elapsed()));
        if !interacted && result.is_ok() {
            return Err("worker_protocol");
        }
        result
    })()
    .map(Zeroizing::new);
    let failed = result
        .as_ref()
        .err()
        .map(|code| InteractionCause::new(*stage, code));
    *stage = Stage::Cleanup;
    let cleaned = worker.cleanup().map_err(ExecutorError::code);
    if cleaned.is_ok() {
        execution.cleanup_finished_us = Some(microseconds(started.elapsed()));
    }
    let final_control = cleaned.and_then(|()| {
        *stage = Stage::AfterCleanup;
        check_control(started, deadline, cancellation, &report).map_err(ExecutorError::code)
    });
    if let Err(code) = final_control {
        execution.interaction_failure = Some(InteractionFailure {
            cause: InteractionCause::new(*stage, code),
            prior: failed,
            worker: execution.worker,
        });
        return Err(code);
    }
    if let Some(cause) = failed {
        execution.interaction_failure = Some(InteractionFailure {
            cause,
            prior: None,
            worker: execution.worker,
        });
    }
    result.map(|mut s| std::mem::take(&mut *s))
}
fn wait(socket: &UnixStream, writing: bool, deadline: Instant) -> Result<(), &'static str> {
    let mut fds = [PollFd::new(
        socket.as_fd(),
        if writing {
            PollFlags::POLLOUT
        } else {
            PollFlags::POLLIN
        },
    )];
    let timeout = PollTimeout::try_from(
        deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(1))
            .as_millis()
            .max(1),
    )
    .map_err(|_| "worker_transport")?;
    match poll(&mut fds, timeout) {
        Ok(_) => Ok(()),
        Err(Errno::EINTR) => Ok(()),
        Err(_) => Err("worker_transport"),
    }
}
pub(super) fn write(
    socket: &mut &UnixStream,
    mut parts: &mut [IoSlice<'_>],
    deadline: Instant,
    check: &impl Fn(Instant) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    while !parts.is_empty() {
        check(deadline)?;
        match socket.write_vectored(parts) {
            Ok(0) => return Err("worker_exited"),
            Ok(n) => IoSlice::advance_slices(&mut parts, n),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                wait(socket, true, deadline)?
            }
            Err(_) => return Err("worker_transport"),
        }
    }
    Ok(())
}
fn read(
    socket: &mut &UnixStream,
    deadline: Instant,
    check: &impl Fn(Instant) -> Result<(), &'static str>,
    program: ekdys_core::PluginProgram<'_>,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    loop {
        let frame = read_frame(socket, deadline, check)?;
        let Some(bytes) = crate::resource::reply(program, &frame) else {
            return Ok(frame);
        };
        let bytes = bytes.map_err(ExecutorError::code)?;
        write(socket, &mut [IoSlice::new(&bytes)], deadline, check)?;
    }
}

fn read_frame(
    socket: &mut &UnixStream,
    deadline: Instant,
    check: &impl Fn(Instant) -> Result<(), &'static str>,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut frame = Zeroizing::new(vec![0; 4]);
    let mut received = 0;
    loop {
        check(deadline)?;
        match socket.read(&mut frame[received..]) {
            Ok(0) => return Err("worker_exited"),
            Ok(n) => received += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                wait(socket, false, deadline)?;
                continue;
            }
            Err(_) => return Err("worker_transport"),
        }
        if received == 4 && frame.len() == 4 {
            let length = protocol::frame_length(
                frame[..4].try_into().expect("header"),
                protocol::MAX_FRAME_BYTES,
            )
            .map_err(ExecutorError::code)?;
            frame.resize(length + 4, 0);
        }
        if received == frame.len() {
            return Ok(frame);
        }
    }
}
