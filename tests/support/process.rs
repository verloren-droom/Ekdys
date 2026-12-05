use std::{
    io::{self, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Capture {
    reader: Option<UnixStream>,
    bytes: Vec<u8>,
    limit: usize,
}

impl Capture {
    fn new(disconnected: bool, limit: usize) -> io::Result<(Self, Stdio)> {
        let (reader, writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        Ok((
            Self {
                reader: (!disconnected).then_some(reader),
                bytes: Vec::new(),
                limit,
            },
            Stdio::from(OwnedFd::from(writer)),
        ))
    }

    fn read_once(&mut self) -> io::Result<bool> {
        let Some(reader) = &mut self.reader else {
            return Ok(false);
        };
        let remaining = self.limit - self.bytes.len();
        let mut buffer = [0; 1_024];
        let length = buffer.len().min(remaining + 1);
        match reader.read(&mut buffer[..length]) {
            Ok(0) => {
                self.reader.take();
                Ok(true)
            }
            Ok(count) if count <= remaining => {
                self.bytes.extend_from_slice(&buffer[..count]);
                Ok(true)
            }
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "child output exceeded its byte budget",
            )),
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

struct ChildOwner {
    child: Option<Child>,
    stdout: Capture,
    stderr: Capture,
}

impl ChildOwner {
    fn collect(&mut self) -> io::Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(5);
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

    fn cleanup(&mut self) -> io::Result<std::process::ExitStatus> {
        self.stdout.reader.take();
        self.stderr.reader.take();
        let child = self.child.as_mut().unwrap();
        let status = match child.try_wait()? {
            Some(status) => status,
            None => match child.kill() {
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
            let _ = self.cleanup();
        }
    }
}

/// Bound both output streams, EOF and the direct child by the same deadline.
pub(super) fn run(
    mut command: Command,
    broken_stdout: bool,
    broken_stderr: bool,
) -> io::Result<(Output, bool)> {
    // Darwin socketpair installs CLOEXEC after creation. Participate in the
    // same admission as production descriptor setup and inheriting launches.
    let mut owner = ekdys_executor::with_launch(
        None,
        || Ok(()),
        io::Error::other("test launch admission unavailable"),
        || {
            let (stdout, stdout_writer) = Capture::new(broken_stdout, 8_192)?;
            let (stderr, stderr_writer) = Capture::new(broken_stderr, 1_024)?;
            command
                .stdin(Stdio::null())
                .stdout(stdout_writer)
                .stderr(stderr_writer);
            let child = command.spawn()?;
            drop(command);
            Ok(ChildOwner {
                child: Some(child),
                stdout,
                stderr,
            })
        },
    )?;
    let result = owner.collect();
    let status = owner.cleanup()?;
    Ok((
        Output {
            status,
            stdout: std::mem::take(&mut owner.stdout.bytes),
            stderr: std::mem::take(&mut owner.stderr.bytes),
        },
        result?,
    ))
}
