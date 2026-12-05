//! Prepare and spawn a worker without extending its lifetime or transport budget.

use super::{
    CancellationSignal, DeadlineReport, ExecutionReport, ExecutorError, WorkerCommand,
    WorkerProcess, check_control, microseconds, milliseconds,
};
use std::{io, os::unix::net::UnixStream, time::Instant};

#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", any(target_env = "gnu", target_env = "musl"))
))]
mod posix;
#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", any(target_env = "gnu", target_env = "musl"))
))]
pub(super) use posix::start;

#[cfg(not(any(
    target_os = "macos",
    all(target_os = "linux", any(target_env = "gnu", target_env = "musl"))
)))]
pub(super) fn start(
    worker: WorkerCommand,
    started: Instant,
    deadline: Instant,
    cancellation: &dyn CancellationSignal,
    report: &mut DeadlineReport,
    execution: &mut ExecutionReport,
    channel: impl FnOnce() -> io::Result<(UnixStream, UnixStream)>,
) -> Result<WorkerProcess, ExecutorError> {
    use std::{
        os::fd::OwnedFd,
        os::unix::process::CommandExt,
        process::{Command, Stdio},
    };
    crate::check_worker_identity()?;
    if !std::path::Path::new(&worker.program).is_absolute() {
        return Err(ExecutorError::Spawn);
    }
    let mut command = Command::new(worker.program);
    command.args(worker.arguments);
    let before_spawn = *report;
    execution.launch_wait_started_us = Some(microseconds(started.elapsed()));
    crate::launch::with_launch(
        Some(deadline),
        || check_control(started, deadline, cancellation, &before_spawn),
        ExecutorError::Transport,
        || {
            execution.launch_admitted_us = Some(microseconds(started.elapsed()));
            let (socket, peer) = channel().map_err(|_| ExecutorError::Transport)?;
            socket
                .set_nonblocking(true)
                .map_err(|_| ExecutorError::Transport)?;
            let stdin = peer.try_clone().map_err(|_| ExecutorError::Transport)?;
            command
                .env_clear()
                .process_group(0)
                .current_dir("/")
                .stdin(Stdio::from(OwnedFd::from(stdin)))
                .stdout(Stdio::from(OwnedFd::from(peer)))
                .stderr(Stdio::null());
            check_control(started, deadline, cancellation, report)?;
            let spawn_started = started.elapsed();
            execution.spawn_started_us = Some(microseconds(spawn_started));
            report.spawn_started_ms = Some(milliseconds(spawn_started));
            let child = command.spawn();
            let spawn_finished = started.elapsed();
            execution.spawn_finished_us = Some(microseconds(spawn_finished));
            // Release both worker-side stdio owners before another launch.
            drop(command);
            let child = child.map_err(|_| ExecutorError::Spawn)?;
            report.spawn_finished_ms = Some(milliseconds(spawn_finished));
            Ok(WorkerProcess {
                child: Some(super::Child::standard(child)),
                socket: Some(socket),
            })
        },
    )
}

#[cfg(all(
    test,
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "netbsd",
        target_os = "openbsd"
    )
))]
mod tests;

#[cfg(all(
    test,
    any(
        target_os = "macos",
        all(target_os = "linux", any(target_env = "gnu", target_env = "musl"))
    )
))]
mod posix_tests;
