//! Shared fixed POSIX worker setup; each platform retains its inheritance boundary.

use super::*;
use nix::{
    spawn::{PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags, posix_spawn},
    sys::signal::{SigSet, Signal},
    unistd::Pid,
};
use std::{
    ffi::CString,
    fs::File,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
};

// Darwin extension from spawn.h. nix preserves unknown bits when setting flags.
#[cfg(target_os = "macos")]
const CLOEXEC_DEFAULT: i32 = 0x4000;

pub(in super::super) fn start(
    command: WorkerCommand,
    started: Instant,
    deadline: Instant,
    cancellation: &dyn CancellationSignal,
    report: &mut DeadlineReport,
    execution: &mut ExecutionReport,
    channel: impl FnOnce() -> io::Result<(UnixStream, UnixStream)>,
) -> Result<WorkerProcess, ExecutorError> {
    crate::check_worker_identity()?;
    if !std::path::Path::new(&command.program).is_absolute() {
        return Err(ExecutorError::Spawn);
    }
    let program = CString::new(command.program.as_bytes()).map_err(|_| ExecutorError::Spawn)?;
    let mut arguments = Vec::with_capacity(command.arguments.len() + 1);
    arguments.push(program);
    for argument in command.arguments {
        arguments.push(CString::new(argument.as_bytes()).map_err(|_| ExecutorError::Spawn)?);
    }
    let before_spawn = *report;
    let (socket, peer, null) = crate::launch::with_descriptor_setup(
        Some(deadline),
        || check_control(started, deadline, cancellation, &before_spawn),
        ExecutorError::Transport,
        || {
            let (socket, peer) = channel().map_err(|_| ExecutorError::Transport)?;
            let socket = UnixStream::from(above_stdio(socket.into())?);
            socket
                .set_nonblocking(true)
                .map_err(|_| ExecutorError::Transport)?;
            // Preserve the completed CLOEXEC setup. Only vacant standard
            // descriptor slots need relocation before constructing dup2 actions.
            let peer = UnixStream::from(above_stdio(peer.into())?);
            let null = above_stdio(
                File::options()
                    .write(true)
                    .open("/dev/null")
                    .map_err(|_| ExecutorError::Transport)?
                    .into(),
            )?;
            if socket.as_raw_fd() < 3 || peer.as_raw_fd() < 3 || null.as_raw_fd() < 3 {
                return Err(ExecutorError::Transport);
            }
            Ok((socket, peer, null))
        },
    )?;

    // These safe setup wrappers must retain POSIX positive-errno failures. The
    // locked local nix patch is part of this launch boundary's required contract.
    let mut attributes = PosixSpawnAttr::init().map_err(|_| ExecutorError::Spawn)?;
    // A worker's group-directed signals must not address its Host's group.
    // Zero requests a fresh group whose identifier is the new child's PID.
    attributes
        .set_pgroup(Pid::from_raw(0))
        .map_err(|_| ExecutorError::Spawn)?;
    let mut defaults = SigSet::empty();
    defaults.add(Signal::SIGPIPE);
    attributes
        .set_sigdefault(&defaults)
        .map_err(|_| ExecutorError::Spawn)?;
    attributes
        .set_sigmask(&SigSet::empty())
        .map_err(|_| ExecutorError::Spawn)?;
    let flags = PosixSpawnFlags::POSIX_SPAWN_SETSIGDEF
        | PosixSpawnFlags::POSIX_SPAWN_SETSIGMASK
        | PosixSpawnFlags::POSIX_SPAWN_SETPGROUP;
    #[cfg(target_os = "macos")]
    let flags = flags | PosixSpawnFlags::from_bits_retain(CLOEXEC_DEFAULT);
    attributes
        .set_flags(flags)
        .map_err(|_| ExecutorError::Spawn)?;
    let mut actions = PosixSpawnFileActions::init().map_err(|_| ExecutorError::Spawn)?;
    // Apply before exec: the native loader must not start in the Host's cwd.
    // Never change the shared parent's directory or fall back on action error.
    actions.add_chdir("/").map_err(|_| ExecutorError::Spawn)?;
    actions
        .add_dup2(peer.as_raw_fd(), 0)
        .map_err(|_| ExecutorError::Spawn)?;
    actions
        .add_dup2(peer.as_raw_fd(), 1)
        .map_err(|_| ExecutorError::Spawn)?;
    actions
        .add_dup2(null.as_raw_fd(), 2)
        .map_err(|_| ExecutorError::Spawn)?;
    // Apply the allowlist after the dup2 actions and before exec. This also
    // excludes unrelated handles inherited from the desktop launcher.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    actions.add_closefrom(3).map_err(|_| ExecutorError::Spawn)?;
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        // Explicitly release file-action sources on launchers without closefrom.
        actions
            .add_close(peer.as_raw_fd())
            .map_err(|_| ExecutorError::Spawn)?;
        actions
            .add_close(null.as_raw_fd())
            .map_err(|_| ExecutorError::Spawn)?;
    }

    let before_spawn = *report;
    #[cfg(target_os = "linux")]
    {
        execution.launch_wait_started_us = Some(microseconds(started.elapsed()));
    }
    let spawn = move || {
        #[cfg(target_os = "linux")]
        {
            execution.launch_admitted_us = Some(microseconds(started.elapsed()));
        }
        check_control(started, deadline, cancellation, report)?;
        let spawn_started = started.elapsed();
        execution.spawn_started_us = Some(microseconds(spawn_started));
        report.spawn_started_ms = Some(milliseconds(spawn_started));
        let spawned = posix_spawn(
            arguments[0].as_c_str(),
            &actions,
            &attributes,
            &arguments,
            &[] as &[&std::ffi::CStr],
        );
        let spawn_finished = started.elapsed();
        execution.spawn_finished_us = Some(microseconds(spawn_finished));
        let pid = spawned.map_err(|_| ExecutorError::Spawn)?;
        // No fallible operation or user callback occurs between obtaining the PID
        // and installing its sole owner. The worker also verifies / at its entry.
        let worker = WorkerProcess {
            child: Some(super::super::Child::direct(pid)),
            socket: Some(socket),
        };
        drop(peer);
        drop(null);
        report.spawn_finished_ms = Some(milliseconds(spawn_finished));
        Ok(worker)
    };
    #[cfg(target_os = "macos")]
    {
        // Darwin closes every undesignated descriptor, including concurrent setup.
        let _ = before_spawn;
        spawn()
    }
    #[cfg(target_os = "linux")]
    {
        // Linux's POSIX flags do not imply close-all. Only the actual inheriting
        // launch excludes descriptor setup; preparation was already released.
        crate::launch::with_launch(
            Some(deadline),
            || check_control(started, deadline, cancellation, &before_spawn),
            ExecutorError::Transport,
            spawn,
        )
    }
}

// All returned descriptors already have CLOEXEC. Relocate only occupied
// standard slots; the consumed original closes before this helper returns.
fn above_stdio(descriptor: OwnedFd) -> Result<OwnedFd, ExecutorError> {
    if descriptor.as_raw_fd() < 3 {
        descriptor.try_clone().map_err(|_| ExecutorError::Transport)
    } else {
        Ok(descriptor)
    }
}
