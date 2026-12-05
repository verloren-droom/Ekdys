//! Fixed captures and one direct-child owner, including failed exchanges.

use super::{DecodedKeys, SUPPLY_BYTES};
use nix::{
    errno::Errno,
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
};
use std::{
    io::{ErrorKind, Read, Write},
    net::Shutdown,
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    process::{Child, ChildStderr, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(super) fn check_control(deadline: Instant, cancelled: &AtomicBool) -> Result<(), &'static str> {
    if cancelled.load(Ordering::Relaxed) {
        return Err("system_credentials_cancelled");
    }
    if Instant::now() >= deadline {
        return Err("system_credentials_timeout");
    }
    Ok(())
}

pub(super) fn load(
    command: Command,
    encrypted: &[u8],
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<DecodedKeys, &'static str> {
    let mut output = Zeroizing::new([0; SUPPLY_BYTES + 1]);
    let size = run(command, encrypted, &mut output[..], deadline, cancelled)?;
    let result = DecodedKeys::from_frame(&output[..size]);
    check_control(deadline, cancelled)?;
    result
}

/// The caller owns a fixed zeroizing output with one extra rejection byte.
/// Both encryption and decryption keep the same single-child lifecycle.
pub(super) fn run(
    mut command: Command,
    input_bytes: &[u8],
    output: &mut [u8],
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<usize, &'static str> {
    let mut owner = ekdys_executor::with_launch(
        Some(deadline),
        || check_control(deadline, cancelled),
        "system_credentials_io",
        move || {
            let (channel, peer) = UnixStream::pair().map_err(|_| "system_credentials_io")?;
            channel
                .set_nonblocking(true)
                .map_err(|_| "system_credentials_io")?;
            let input = peer.try_clone().map_err(|_| "system_credentials_io")?;
            command
                .stdin(Stdio::from(OwnedFd::from(input)))
                .stdout(Stdio::from(OwnedFd::from(peer)))
                .stderr(Stdio::piped());
            check_control(deadline, cancelled)?;
            let spawned = command.spawn();
            drop(command);
            let mut child = spawned.map_err(|_| "system_credentials_unavailable")?;
            Ok(Process {
                channel: Some(channel),
                diagnostic: child.stderr.take(),
                child: Some(child),
            })
        },
    )?;
    let result = owner.capture(input_bytes, output, deadline, cancelled);
    owner.cleanup()?;
    check_control(deadline, cancelled)?;
    result
}

struct Process {
    child: Option<Child>,
    channel: Option<UnixStream>,
    diagnostic: Option<ChildStderr>,
}

impl Process {
    fn capture(
        &mut self,
        input_bytes: &[u8],
        output: &mut [u8],
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<usize, &'static str> {
        nonblocking(self.diagnostic.as_ref().ok_or("system_credentials_io")?)?;
        let mut diagnostic = Zeroizing::new([0; 1]);
        let (mut output_bytes, mut diagnostic_bytes) = (0, 0);
        let (mut input_written, mut input_closed) = (0, false);
        loop {
            check_control(deadline, cancelled)?;
            let status = self
                .child
                .as_mut()
                .ok_or("system_credentials_cleanup")?
                .try_wait()
                .map_err(|_| "system_credentials_io")?;
            if status.is_some_and(|status| !status.success()) {
                // Systemd does not expose a stable per-failure exit protocol.
                // Do not invent Locked/Missing status or echo its diagnostics.
                return Err("system_credentials_unavailable");
            }
            let mut progress = read_once(
                &mut self.diagnostic,
                &mut diagnostic[..],
                &mut diagnostic_bytes,
            )?;
            if diagnostic_bytes != 0 {
                return Err("system_credentials_output");
            }
            if let Some(channel) = &mut self.channel {
                if input_written < input_bytes.len() {
                    match channel.write(&input_bytes[input_written..]) {
                        Ok(0) => return Err("system_credentials_io"),
                        Ok(count) => {
                            input_written += count;
                            progress = true;
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                ErrorKind::Interrupted | ErrorKind::WouldBlock
                            ) => {}
                        Err(_) => return Err("system_credentials_io"),
                    }
                }
                if input_written == input_bytes.len() && !input_closed {
                    channel
                        .shutdown(Shutdown::Write)
                        .map_err(|_| "system_credentials_io")?;
                    input_closed = true;
                }
            }
            progress |= read_once(&mut self.channel, output, &mut output_bytes)?;
            if output_bytes == output.len() {
                return Err("system_credentials_output");
            }
            if status.is_some() && self.channel.is_none() && self.diagnostic.is_none() {
                if input_written != input_bytes.len() || !input_closed {
                    return Err("system_credentials_output");
                }
                check_control(deadline, cancelled)?;
                return Ok(output_bytes);
            }
            if !progress {
                self.wait(input_written < input_bytes.len(), deadline)?;
            }
        }
    }

    fn wait(&self, writing: bool, deadline: Instant) -> Result<(), &'static str> {
        let duration = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(10));
        if duration < Duration::from_millis(1) {
            std::thread::sleep(duration);
            return Ok(());
        }
        let timeout = PollTimeout::try_from(duration).map_err(|_| "system_credentials_io")?;
        let events = PollFlags::POLLIN
            | if writing {
                PollFlags::POLLOUT
            } else {
                PollFlags::empty()
            };
        match (&self.channel, &self.diagnostic) {
            (Some(output), Some(diagnostic)) => wait(
                [
                    PollFd::new(output.as_fd(), events),
                    PollFd::new(diagnostic.as_fd(), PollFlags::POLLIN),
                ],
                timeout,
            ),
            (Some(output), None) => wait([PollFd::new(output.as_fd(), events)], timeout),
            (None, Some(diagnostic)) => wait(
                [PollFd::new(diagnostic.as_fd(), PollFlags::POLLIN)],
                timeout,
            ),
            (None, None) => {
                std::thread::sleep(duration);
                Ok(())
            }
        }
    }

    fn cleanup(&mut self) -> Result<(), &'static str> {
        self.channel.take();
        self.diagnostic.take();
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        match child.try_wait() {
            Ok(Some(_)) => {}
            _ => match child.kill() {
                Ok(()) => {
                    child.wait().map_err(|_| "system_credentials_cleanup")?;
                }
                Err(_) => match child.try_wait() {
                    Ok(Some(_)) => {}
                    _ => return Err("system_credentials_cleanup"),
                },
            },
        }
        self.child.take();
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

fn nonblocking(fd: &impl AsFd) -> Result<(), &'static str> {
    let flags = fcntl(fd, FcntlArg::F_GETFL).map_err(|_| "system_credentials_io")?;
    fcntl(
        fd,
        FcntlArg::F_SETFL(OFlag::from_bits_retain(flags) | OFlag::O_NONBLOCK),
    )
    .map(|_| ())
    .map_err(|_| "system_credentials_io")
}

fn read_once(
    stream: &mut Option<impl Read>,
    bytes: &mut [u8],
    received: &mut usize,
) -> Result<bool, &'static str> {
    let Some(reader) = stream else {
        return Ok(false);
    };
    if *received >= bytes.len() {
        return Err("system_credentials_output");
    }
    match reader.read(&mut bytes[*received..]) {
        Ok(0) => {
            stream.take();
            Ok(true)
        }
        Ok(count) => {
            *received += count;
            Ok(true)
        }
        Err(error) if matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {
            Ok(false)
        }
        Err(_) => Err("system_credentials_io"),
    }
}

fn wait<const N: usize>(
    mut descriptors: [PollFd<'_>; N],
    timeout: PollTimeout,
) -> Result<(), &'static str> {
    match poll(&mut descriptors, timeout) {
        Ok(_) => {
            if descriptors.iter().any(|descriptor| {
                descriptor
                    .revents()
                    .is_none_or(|events| events.contains(PollFlags::POLLNVAL))
            }) {
                return Err("system_credentials_io");
            }
            Ok(())
        }
        Err(Errno::EINTR) => Ok(()),
        Err(_) => Err("system_credentials_io"),
    }
}
