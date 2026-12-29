use crate::{
    CancellationSignal, DeadlineReport, DeadlineStage, ExecutionReport, ExecutorError,
    InteractionCause, InteractionFailure, InteractionStage as Stage, WORKER_LIMITS_EXIT_CODE,
    WorkerCommand, check_control, milliseconds, protocol, report::microseconds,
    response::ResponseFrame,
};
use ekdys_windows_worker::WorkerProcess;
use std::{
    io::{self, Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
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
    let mut invocation = Invocation {
        started,
        deadline,
        phase: deadline,
        cancellation,
        execution,
        stage: Stage::Prepare,
        report: DeadlineReport::before_prepare(),
    };
    invocation.run(command, program, input, None)
}

pub(crate) fn execute_interactive(
    command: WorkerCommand,
    program: ekdys_core::PluginProgram<'_>,
    input: &str,
    deadline: Instant,
    cancellation: &dyn CancellationSignal,
    execution: &mut ExecutionReport,
    exchange: impl FnOnce(&str) -> Result<String, &'static str>,
) -> Result<String, &'static str> {
    *execution = ExecutionReport::default();
    let started = Instant::now();
    let mut invocation = Invocation {
        started,
        deadline,
        phase: deadline.min(started + Duration::from_secs(1)),
        cancellation,
        execution,
        stage: Stage::Prepare,
        report: DeadlineReport::before_prepare(),
    };
    let result = invocation.run(command, program, input, Some(Box::new(exchange)));
    if let Err(error) = result {
        let cause = InteractionCause::new(invocation.stage, error.code());
        execution
            .interaction_failure
            .get_or_insert(InteractionFailure {
                cause,
                prior: None,
                worker: execution.worker,
            });
    }
    result.map_err(ExecutorError::code)
}

type Exchange<'a> = Box<dyn FnOnce(&str) -> Result<String, &'static str> + 'a>;

struct Invocation<'a> {
    started: Instant,
    deadline: Instant,
    phase: Instant,
    report: DeadlineReport,
    cancellation: &'a dyn CancellationSignal,
    execution: &'a mut ExecutionReport,
    stage: Stage,
}

impl Invocation<'_> {
    fn run(
        &mut self,
        command: WorkerCommand,
        program: ekdys_core::PluginProgram<'_>,
        input: &str,
        exchange: Option<Exchange<'_>>,
    ) -> Result<String, ExecutorError> {
        let started = self.started;
        let interactive = exchange.is_some();
        let mode = if interactive {
            protocol::InvocationMode::Interactive
        } else {
            protocol::InvocationMode::Call
        };
        self.check()?;
        if program.source.len() > protocol::MAX_SOURCE_BYTES {
            return Err(ExecutorError::SourceTooLarge);
        }
        ekdys_core::validate_json(input).map_err(|_| ExecutorError::InvalidInput)?;
        let path = Path::new(&command.program);
        if !path.is_absolute() || !command.arguments.is_empty() {
            return Err(ExecutorError::Spawn);
        }
        let frame = protocol::encode_request(program, input, mode)?;
        self.report.request_frame_bytes = frame.len();
        self.execution.prepared_us = Some(microseconds(started.elapsed()));
        self.stage = Stage::Spawn;
        self.report.stage = DeadlineStage::BeforeSpawn;
        self.check()?;
        let spawn_started = started.elapsed();
        self.report.spawn_started_ms = Some(milliseconds(spawn_started));
        self.execution.spawn_started_us = Some(microseconds(spawn_started));
        let spawned = WorkerProcess::spawn(path);
        let spawn_finished = started.elapsed();
        self.report.spawn_finished_ms = Some(milliseconds(spawn_finished));
        self.execution.spawn_finished_us = Some(microseconds(spawn_finished));
        let (mut child, input, mut output) = match spawned {
            Ok(worker) => worker,
            Err(error) => {
                self.check()?;
                return Err(match error.kind() {
                    io::ErrorKind::NotFound => ExecutorError::Spawn,
                    _ => ExecutorError::LimitsUnavailable,
                });
            }
        };
        self.stage = Stage::RequestWrite;
        self.report.stage = DeadlineStage::Exchange;
        let written = AtomicUsize::new(0);
        let result = thread::scope(|scope| {
            // Windows requires the launching thread to keep servicing debug events.
            // Only the writer can block in the pipe, including during continuation.
            let (sender, reply) = if interactive || !program.resources.is_empty() {
                let (tx, rx) = mpsc::sync_channel(1);
                (Some(tx), Some(rx))
            } else {
                (None, None)
            };
            let dialogue = Dialogue {
                program,
                exchange,
                sender,
            };
            let writer = thread::Builder::new().spawn_scoped(scope, || {
                send_request(input, &frame, &written, reply, started)
            });
            let result = if let Ok(writer) = &writer {
                self.drive(&mut child, &mut output, &written, writer, dialogue)
            } else {
                Err(ExecutorError::Transport)
            };
            // drive has dropped the reply sender. Finish the child before joining
            // so a failed or cancelled call also releases a blocked pipe write.
            let cleanup = child.finish();
            let sent = writer.ok().map(|writer| writer.join());
            if cleanup.is_err() {
                self.record_failure(
                    Stage::Cleanup,
                    ExecutorError::CleanupFailed,
                    &result,
                    interactive,
                );
                return Err(ExecutorError::CleanupFailed);
            }
            self.execution.cleanup_finished_us = Some(microseconds(started.elapsed()));
            match sent {
                Some(Ok(Ok(duration))) => {
                    self.execution.request_finished_us = Some(microseconds(duration))
                }
                Some(Ok(Err(error))) if result.is_ok() => return Err(error),
                _ if result.is_ok() => return Err(ExecutorError::Transport),
                _ => (),
            }
            result
        });
        if matches!(result, Err(ExecutorError::CleanupFailed)) {
            return Err(ExecutorError::CleanupFailed);
        }
        self.report.stage = DeadlineStage::AfterCleanup;
        if let Err(error) = check_control(started, self.deadline, self.cancellation, &self.report) {
            self.record_failure(Stage::AfterCleanup, error, &result, interactive);
            return Err(match (error, result) {
                (
                    ExecutorError::DeadlineExceeded(_),
                    Err(ExecutorError::DeadlineExceeded(first)),
                ) => ExecutorError::DeadlineExceeded(first),
                (error, _) => error,
            });
        }
        result.map(|mut output| std::mem::take(&mut *output))
    }

    fn check(&self) -> Result<(), ExecutorError> {
        check_control(self.started, self.phase, self.cancellation, &self.report)
    }

    fn record_failure(
        &mut self,
        stage: Stage,
        error: ExecutorError,
        result: &Result<Zeroizing<String>, ExecutorError>,
        interactive: bool,
    ) {
        if interactive {
            self.execution.interaction_failure = Some(InteractionFailure {
                cause: InteractionCause::new(stage, error.code()),
                prior: result
                    .as_ref()
                    .err()
                    .map(|e| InteractionCause::new(self.stage, e.code())),
                worker: self.execution.worker,
            });
        }
    }

    fn drive(
        &mut self,
        child: &mut WorkerProcess,
        output: &mut impl Read,
        written: &AtomicUsize,
        writer: &thread::ScopedJoinHandle<'_, Result<Duration, ExecutorError>>,
        mut dialogue: Dialogue<'_, '_>,
    ) -> Result<Zeroizing<String>, ExecutorError> {
        let mut received = ResponseFrame::new();
        loop {
            self.check()?;
            let writer_finished = writer.is_finished();
            self.report.request_written = written.load(Ordering::Relaxed);
            let sent = self.report.request_written == self.report.request_frame_bytes;
            if !sent && self.report.worker_exited && writer_finished {
                return Err(ExecutorError::WorkerExited);
            }
            if sent && self.stage == Stage::RequestWrite {
                self.stage = Stage::RequestRead;
            }
            // An interaction can authorize a real operation. The complete original
            // request must have gone through first.
            let progressed = if sent && !self.report.response_eof {
                self.receive(output, &mut received, &mut dialogue)?
            } else {
                false
            };
            if !self.report.worker_exited {
                let wait = if progressed {
                    0
                } else {
                    milliseconds(self.phase.saturating_duration_since(Instant::now())).min(1) as u32
                };
                if let Some(status) = child.service(wait).map_err(|_| ExecutorError::Transport)? {
                    self.report.worker_exited = true;
                    self.execution.worker_exited_us = Some(microseconds(self.started.elapsed()));
                    if status == u32::from(WORKER_LIMITS_EXIT_CODE) {
                        return Err(ExecutorError::LimitsUnavailable);
                    }
                    if status != 0 {
                        return Err(ExecutorError::WorkerExited);
                    }
                }
            }
            if self.report.worker_exited && self.report.response_eof {
                self.stage = if dialogue.exchange.is_some() {
                    Stage::RequestValidation
                } else {
                    Stage::ResponseValidation
                };
                self.report.stage = DeadlineStage::ResponseValidation;
                self.check()?;
                let result =
                    protocol::decode_response(received.bytes(), &mut self.execution.worker)
                        .map(Zeroizing::new);
                self.execution.validation_finished_us = Some(microseconds(self.started.elapsed()));
                if dialogue.exchange.is_some() && result.is_ok() {
                    return Err(ExecutorError::Protocol);
                }
                return result;
            }
        }
    }

    fn receive(
        &mut self,
        output: &mut impl Read,
        received: &mut ResponseFrame,
        dialogue: &mut Dialogue<'_, '_>,
    ) -> Result<bool, ExecutorError> {
        let read = received.read(output, self.started, &mut self.report, self.execution)?;
        if read == Some(0) {
            self.stage = Stage::WorkerExit;
            self.report.response_eof = true;
            self.execution.response_eof_us = Some(microseconds(self.started.elapsed()));
            return Ok(true);
        }
        if self.execution.response_complete_us.is_none() && received.complete() {
            if let Some(data) = crate::resource::reply(dialogue.program, received.bytes()) {
                received.reset(&mut self.report, self.execution);
                dialogue.send(Reply::Resource(data?))?;
                return Ok(true);
            }
            if received.bytes().get(4) == Some(&protocol::INTERACTION) {
                self.stage = Stage::RequestValidation;
                let callback = dialogue.exchange.take().ok_or(ExecutorError::Protocol)?;
                let text = protocol::interaction_text(&received.bytes()[4..])?;
                self.check()?;
                let remaining = self
                    .phase
                    .checked_duration_since(Instant::now())
                    .ok_or(ExecutorError::DeadlineExceeded(self.report))?;
                self.stage = Stage::HostExchange;
                let reply = Zeroizing::new(callback(text).map_err(ExecutorError::Runtime)?);
                self.stage = Stage::ReplyWrite;
                self.phase = self.deadline.min(Instant::now() + remaining);
                self.check()?;
                dialogue.send(Reply::Interaction(reply))?;
                if dialogue.program.resources.is_empty() {
                    dialogue.sender = None;
                }
                self.stage = Stage::ResponseRead;
                received.reset(&mut self.report, self.execution);
                return Ok(true);
            }
            dialogue.sender = None;
            self.stage = Stage::ResponseEof;
            self.execution.response_complete_us = Some(microseconds(self.started.elapsed()));
        }
        Ok(read.is_some())
    }
}

struct Dialogue<'a, 'b> {
    program: ekdys_core::PluginProgram<'a>,
    exchange: Option<Exchange<'b>>,
    sender: Option<mpsc::SyncSender<Reply>>,
}

enum Reply {
    Resource(Zeroizing<Vec<u8>>),
    Interaction(Zeroizing<String>),
}

impl Dialogue<'_, '_> {
    fn send(&self, reply: Reply) -> Result<(), ExecutorError> {
        self.sender
            .as_ref()
            .ok_or(ExecutorError::Protocol)?
            .try_send(reply)
            .map_err(|_| ExecutorError::Transport)
    }
}

fn send_request(
    mut input: impl Write,
    mut pending: &[u8],
    written: &AtomicUsize,
    reply: Option<mpsc::Receiver<Reply>>,
    started: Instant,
) -> Result<Duration, ExecutorError> {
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
    let written_at = started.elapsed();
    if let Some(replies) = reply {
        for reply in replies {
            match reply {
                Reply::Resource(data) => input
                    .write_all(&data)
                    .map_err(|_| ExecutorError::Transport)?,
                Reply::Interaction(text) => protocol::write_interaction(&mut input, &text)?,
            }
        }
    }
    drop(input);
    Ok(written_at)
}
