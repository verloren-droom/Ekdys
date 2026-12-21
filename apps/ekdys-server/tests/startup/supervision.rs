use std::{
    io::{self, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, ChildStdin, Command, ExitStatus, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) const MAX_STDOUT_BYTES: usize = 8_192;
pub(super) const MAX_STDERR_BYTES: usize = 1_024;

// On Darwin, creating a pipe/socket and marking it close-on-exec are separate
// operations. An overlapping long-lived child can hold another test's writer
// open and keep its server waiting for EOF. Never hold admission during I/O.
pub(super) fn launch<T>(prepare: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    ekdys_executor::with_launch(
        None,
        || Ok(()),
        io::Error::other("startup launch admission unavailable"),
        prepare,
    )
}

/// Prepare both ends before handing either to a command or performing I/O.
pub(super) fn private_channel() -> (UnixStream, UnixStream) {
    ekdys_executor::with_descriptor_setup(
        None,
        || Ok(()),
        io::Error::other("startup channel admission unavailable"),
        UnixStream::pair,
    )
    .expect("startup private channel")
}

#[derive(Clone, Copy)]
pub(super) enum OutputMode {
    Capture,
    Disconnected,
    Discard,
}

struct Capture {
    reader: Option<UnixStream>,
    bytes: Vec<u8>,
    limit: usize,
    name: &'static str,
}

impl Capture {
    fn prepare(mode: OutputMode, limit: usize, name: &'static str) -> io::Result<(Self, Stdio)> {
        let mut capture = Self {
            reader: None,
            bytes: Vec::new(),
            limit,
            name,
        };
        let output = match mode {
            OutputMode::Capture | OutputMode::Disconnected => {
                let (reader, writer) = UnixStream::pair()?;
                if matches!(mode, OutputMode::Capture) {
                    reader.set_nonblocking(true)?;
                    capture.reader = Some(reader);
                }
                Stdio::from(OwnedFd::from(writer))
            }
            OutputMode::Discard => Stdio::null(),
        };
        Ok((capture, output))
    }

    fn read_once(&mut self) -> io::Result<bool> {
        let Some(reader) = &mut self.reader else {
            return Ok(false);
        };
        // One bounded read per stream per loop, including a one-byte probe
        // after the exact budget. Continuous output cannot starve supervision.
        let mut buffer = [0; 4_096];
        let remaining = self.limit - self.bytes.len();
        let length = buffer.len().min(remaining + 1);
        match reader.read(&mut buffer[..length]) {
            Ok(0) => {
                self.reader.take();
                Ok(true)
            }
            Ok(count) => {
                if count > remaining {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("startup {} exceeded its byte budget", self.name),
                    ));
                }
                self.bytes.extend_from_slice(&buffer[..count]);
                Ok(true)
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
}

/// Own only this direct child and its capture endpoints, never arbitrary PIDs.
pub(super) struct ChildOwner {
    child: Option<Child>,
    stdout: Capture,
    stderr: Capture,
}

impl ChildOwner {
    pub(super) fn spawn(
        command: Command,
        stdout: OutputMode,
        stderr: OutputMode,
    ) -> io::Result<Self> {
        Self::spawn_with_stdout_limit(command, stdout, stderr, MAX_STDOUT_BYTES)
    }

    pub(super) fn spawn_with_stdout_limit(
        mut command: Command,
        stdout: OutputMode,
        stderr: OutputMode,
        stdout_limit: usize,
    ) -> io::Result<Self> {
        launch(move || {
            let (stdout, stdout_writer) = Capture::prepare(stdout, stdout_limit, "stdout")?;
            let (stderr, stderr_writer) = Capture::prepare(stderr, MAX_STDERR_BYTES, "stderr")?;
            command.stdout(stdout_writer).stderr(stderr_writer);
            let child = command.spawn()?;
            // Release the parent's copies before admitting another launch.
            drop(command);
            Ok(Self {
                child: Some(child),
                stdout,
                stderr,
            })
        })
    }

    pub(super) fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.as_mut()?.stdin.take()
    }

    pub(super) fn disconnect_stdout(&mut self) {
        self.stdout.reader.take();
    }

    pub(super) fn captured_stderr(&self) -> &[u8] {
        &self.stderr.bytes
    }

    pub(super) fn first_stdout_line(&mut self, deadline: Instant) -> io::Result<Option<Vec<u8>>> {
        self.stdout_line_after(&mut 0, deadline)
    }

    /// Read the next complete line without discarding captured evidence. The
    /// interactive controller owns its offset; finish retains the original
    /// stream and enforces this owner's same total budget and deadline.
    pub(super) fn stdout_line_after(
        &mut self,
        offset: &mut usize,
        deadline: Instant,
    ) -> io::Result<Option<Vec<u8>>> {
        if *offset > self.stdout.bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid stdout offset",
            ));
        }
        loop {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "startup challenge deadline",
                ));
            }
            self.child.as_mut().unwrap().try_wait()?;
            let stdout_progress = self.stdout.read_once()?;
            let stderr_progress = self.stderr.read_once()?;
            if let Some(length) = self.stdout.bytes[*offset..]
                .iter()
                .position(|byte| *byte == b'\n')
            {
                let end = *offset + length + 1;
                let line = self.stdout.bytes[*offset..end].to_vec();
                *offset = end;
                return Ok(Some(line));
            }
            if self.stdout.reader.is_none() {
                return Ok(None);
            }
            if !stdout_progress && !stderr_progress {
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    pub(super) fn finish(self, timeout: Duration) -> io::Result<(Output, bool)> {
        self.finish_until(Instant::now().checked_add(timeout))
    }

    pub(super) fn finish_at(self, deadline: Instant) -> io::Result<(Output, bool)> {
        self.finish_until(Some(deadline))
    }

    fn finish_until(mut self, deadline: Option<Instant>) -> io::Result<(Output, bool)> {
        let result = match deadline {
            Some(deadline) => self.collect(deadline),
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid startup deadline",
            )),
        };
        // Close both readers and reap the direct child before reporting any
        // capture failure. Cleanup failure takes priority and Drop retries it.
        let status = self.cleanup()?;
        let timed_out = result?;
        Ok((
            Output {
                status,
                stdout: std::mem::take(&mut self.stdout.bytes),
                stderr: std::mem::take(&mut self.stderr.bytes),
            },
            timed_out,
        ))
    }

    fn collect(&mut self, deadline: Instant) -> io::Result<bool> {
        loop {
            if Instant::now() >= deadline {
                return Ok(true);
            }
            let exited = self.child.as_mut().unwrap().try_wait()?.is_some();
            let stdout_progress = self.stdout.read_once()?;
            let stderr_progress = self.stderr.read_once()?;
            if exited && self.stdout.reader.is_none() && self.stderr.reader.is_none() {
                return Ok(Instant::now() >= deadline);
            }
            if !stdout_progress && !stderr_progress {
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn cleanup(&mut self) -> io::Result<ExitStatus> {
        self.stdout.reader.take();
        self.stderr.reader.take();
        let child = self.child.as_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "startup child already released")
        })?;
        let status = match child.try_wait() {
            Ok(Some(status)) => status,
            _ => match child.kill() {
                Ok(()) => child.wait()?,
                Err(error) => match child.try_wait()? {
                    Some(status) => status,
                    None => return Err(error),
                },
            },
        };
        self.child.take();
        Ok(status)
    }
}

impl Drop for ChildOwner {
    fn drop(&mut self) {
        if self.child.is_some() {
            // Normal paths call cleanup explicitly and report its errors.
            // Unwinding retries the same owned direct child without panicking.
            let _ = self.cleanup();
        }
    }
}

#[cfg(test)]
#[path = "supervision/tests.rs"]
mod tests;
