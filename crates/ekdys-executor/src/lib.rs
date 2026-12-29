//! Bounded local process transport and first-party JavaScript execution.
//! A separate process is not an OS sandbox or a process-tree resource limit.

#[cfg(unix)]
mod identity;
#[cfg(unix)]
mod launch;
#[cfg(unix)]
pub mod local_channel;
#[cfg(any(unix, windows))]
mod process_dumps;
mod protocol;
mod resource;
pub use resource::{RESOURCE_TRANSFER_BYTES, read_resource};
mod report;
#[cfg(any(unix, windows))]
mod response;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use serde::Serialize;
use std::{
    ffi::{OsStr, OsString},
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(unix)]
pub use identity::check_worker_identity;
#[cfg(unix)]
pub use launch::{with_descriptor_setup, with_launch};
#[cfg(any(unix, windows))]
pub use process_dumps::disable_process_dumps;
pub use protocol::{
    InvocationMode, MAX_FRAME_BYTES, MAX_REQUEST_FRAME_BYTES, MAX_SOURCE_BYTES, Request, Response,
    read_interaction, read_request, require_eof, write_interaction, write_response,
};
pub use report::{
    ExecutionReport, InteractionCause, InteractionFailure, InteractionStage, WorkerReport,
};

/// Reserved startup failure of the trusted internal worker, before VM creation.
pub const WORKER_LIMITS_EXIT_CODE: u8 = 78;

/// The absolute trusted worker executable and explicit, non-secret arguments.
/// Environment, working directory, stdio and launch hooks belong to the executor.
pub struct WorkerCommand {
    program: OsString,
    arguments: Vec<OsString>,
}

impl WorkerCommand {
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        Self {
            program: program.as_ref().to_owned(),
            arguments: Vec::new(),
        }
    }

    pub fn arg(&mut self, argument: impl AsRef<OsStr>) -> &mut Self {
        self.arguments.push(argument.as_ref().to_owned());
        self
    }

    pub fn args<I, S>(&mut self, arguments: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.arguments
            .extend(arguments.into_iter().map(|arg| arg.as_ref().to_owned()));
        self
    }
}

/// A borrowed stop observation; it grants no authority and owns no resources.
/// Callers may combine their existing cancellation flags and deadlines without
/// transferring those owners to the executor or creating a monitoring thread.
pub trait CancellationSignal {
    fn is_cancelled(&self) -> bool;
}

impl<F: Fn() -> bool + ?Sized> CancellationSignal for F {
    fn is_cancelled(&self) -> bool {
        self()
    }
}

/// A trusted caller-owned cancellation flag; never transferred to the worker.
#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

impl CancellationSignal for Cancellation {
    fn is_cancelled(&self) -> bool {
        Cancellation::is_cancelled(self)
    }
}

/// The parent-side checkpoint where the host deadline was first observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeadlineStage {
    BeforePrepare,
    BeforeSpawn,
    Exchange,
    ResponseValidation,
    AfterCleanup,
}

impl DeadlineStage {
    pub fn code(self) -> &'static str {
        match self {
            Self::BeforePrepare => "before_prepare",
            Self::BeforeSpawn => "before_spawn",
            Self::Exchange => "exchange",
            Self::ResponseValidation => "response_validation",
            Self::AfterCleanup => "after_cleanup",
        }
    }
}

/// Last observed transport progress, without content or resource ownership.
/// Byte counts include frame headers; writes do not prove worker consumption.
/// Times are cumulative parent-side milliseconds, rounded down and saturated.
/// Spawn boundaries do not establish that the worker has started executing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DeadlineReport {
    pub stage: DeadlineStage,
    pub elapsed_ms: u64,
    pub spawn_started_ms: Option<u64>,
    pub spawn_finished_ms: Option<u64>,
    pub request_frame_bytes: usize,
    pub request_written: usize,
    pub response_received: usize,
    pub response_frame_bytes: Option<usize>,
    pub response_eof: bool,
    pub worker_exited: bool,
}

#[cfg(any(unix, windows))]
impl DeadlineReport {
    fn before_prepare() -> Self {
        Self {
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
        }
    }
}

/// Diagnostics omit source, payloads, environment, paths and exceptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutorError {
    InvalidLimits,
    SourceTooLarge,
    InvalidInput,
    Unsupported,
    Spawn,
    Transport,
    Resource(&'static str),
    Protocol,
    WorkerExited,
    LimitsUnavailable,
    DeadlineExceeded(DeadlineReport),
    Cancelled,
    CleanupFailed,
    Runtime(&'static str),
}

impl ExecutorError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidLimits => "worker_invalid_limits",
            Self::SourceTooLarge => "source_too_large",
            Self::InvalidInput => "invalid_input",
            Self::Unsupported => "worker_unsupported",
            Self::Spawn => "worker_spawn",
            Self::Transport => "worker_transport",
            Self::Protocol => "worker_protocol",
            Self::WorkerExited => "worker_exited",
            Self::LimitsUnavailable => "worker_limits_unavailable",
            Self::DeadlineExceeded(_) => "worker_deadline_exceeded",
            Self::Cancelled => "worker_cancelled",
            Self::CleanupFailed => "worker_cleanup_failed",
            Self::Resource(code) | Self::Runtime(code) => code,
        }
    }
}

impl fmt::Display for ExecutorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ExecutorError {}

/// Execute one request in a caller-selected trusted worker binary.
///
/// The Unix implementation supplies an unnamed inherited OS channel, clears the
/// environment, discards stderr and owns the direct child through reaping. It
/// refuses root/mixed real-effective primary identities and creates a fresh
/// child process group before exec, leaving the parent's group unchanged. It
/// does not restrict that OS user's filesystem/network rights or descendants.
/// The trusted worker must change its directory to `/` at entry, before request
/// handling. The macOS launcher also sets `/` before exec, including the native
/// loader. Selecting another executable still requires reviewing its native code.
/// The caller's report is reset and completed for every returned result.
pub fn execute<'a>(
    command: WorkerCommand,
    program: impl Into<ekdys_core::PluginProgram<'a>>,
    input: &str,
    timeout: Duration,
    cancellation: &dyn CancellationSignal,
    report: &mut ExecutionReport,
) -> Result<String, ExecutorError> {
    *report = ExecutionReport::default();
    let started = Instant::now();
    #[cfg(unix)]
    let result = unix::execute(
        command,
        program.into(),
        input,
        timeout,
        cancellation,
        started,
        report,
    );
    #[cfg(windows)]
    let result = windows::execute(
        command,
        program.into(),
        input,
        timeout,
        cancellation,
        started,
        report,
    );
    #[cfg(not(any(unix, windows)))]
    let result = {
        let _ = (command, program, input, timeout, cancellation);
        Err(ExecutorError::Unsupported)
    };
    report.elapsed_us = Some(report::microseconds(started.elapsed()));
    result
}

#[cfg(any(unix, windows))]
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

#[cfg(any(unix, windows))]
fn milliseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Fresh worker with exactly one parent-owned request/continuation. The Host
/// callback owns all authorization and network effects; no callback is serialized.
#[cfg(any(unix, windows))]
pub fn execute_interactive<'a>(
    command: WorkerCommand,
    program: impl Into<ekdys_core::PluginProgram<'a>>,
    input: &str,
    deadline: Instant,
    cancellation: &dyn CancellationSignal,
    report: &mut ExecutionReport,
    exchange: impl FnOnce(&str) -> Result<String, &'static str>,
) -> Result<String, &'static str> {
    let started = Instant::now();
    #[cfg(unix)]
    use unix::interactive::execute;
    #[cfg(windows)]
    use windows::execute_interactive as execute;
    let result = execute(
        command,
        program.into(),
        input,
        deadline,
        cancellation,
        report,
        exchange,
    );
    report.elapsed_us = Some(report::microseconds(started.elapsed()));
    result
}
