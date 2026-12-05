//! One direct child, its actual FIFO endpoints and fixed zeroizing captures.

#[cfg(test)]
#[path = "child_tests.rs"]
mod tests;

use super::check_control;
use crate::{
    bootstrap::provider::{REQUEST_BYTES, RESPONSE_BYTES},
    encoding::parse_hex,
    provider::record::{CALL_CHALLENGE_BYTES, ProviderCallPolicy},
};
use nix::{
    errno::Errno,
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
};
use std::{
    io::{ErrorKind, Read, Write},
    os::fd::AsFd,
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

const CHALLENGE_PREFIX: &[u8] = b"provider_call_challenge ";
const CHALLENGE_LINE_BYTES: usize = CHALLENGE_PREFIX.len() + CALL_CHALLENGE_BYTES * 2 + 1;
const STDOUT_BYTES: usize = CHALLENGE_LINE_BYTES + RESPONSE_BYTES;
const STDERR_BYTES: usize = 1024;
const REQUEST_IN_CHALLENGE: std::ops::Range<usize> = 64..176;
const MAX_POLL_WAIT: Duration = Duration::from_millis(10);

pub(super) struct ProviderChild {
    child: Option<Child>,
    input: Option<ChildStdin>,
    output: Option<ChildStdout>,
    diagnostic: Option<ChildStderr>,
}

impl ProviderChild {
    pub(super) fn spawn(
        mut command: Command,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Self, &'static str> {
        let mut owner = ekdys_executor::with_launch(
            Some(deadline),
            || check_control(deadline, cancelled),
            "provider_process_spawn",
            move || {
                command
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                check_control(deadline, cancelled)?;
                let spawned = command.spawn();
                drop(command);
                let mut child = spawned.map_err(|_| "provider_process_spawn")?;
                Ok(Self {
                    input: child.stdin.take(),
                    output: child.stdout.take(),
                    diagnostic: child.stderr.take(),
                    child: Some(child),
                })
            },
        )?;
        let prepared = (|| {
            nonblocking(owner.input.as_ref().ok_or("provider_process_io")?)?;
            nonblocking(owner.output.as_ref().ok_or("provider_process_io")?)?;
            nonblocking(owner.diagnostic.as_ref().ok_or("provider_process_io")?)
        })();
        if let Err(error) = prepared {
            owner.cleanup()?;
            return Err(error);
        }
        Ok(owner)
    }

    pub(super) fn exchange(
        mut self,
        request: &[u8; REQUEST_BYTES],
        policy: &ProviderCallPolicy,
        caller_seed: Zeroizing<[u8; 32]>,
        master: Zeroizing<[u8; 32]>,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Zeroizing<[u8; RESPONSE_BYTES]>, &'static str> {
        let response =
            self.exchange_inner(request, policy, caller_seed, master, deadline, cancelled);
        // The one consumed owner reports cleanup failures before any response
        // leaves it. Drop retains only the same direct-child unwind fallback.
        self.cleanup()?;
        check_control(deadline, cancelled)?;
        response
    }

    fn exchange_inner(
        &mut self,
        request: &[u8; REQUEST_BYTES],
        policy: &ProviderCallPolicy,
        caller_seed: Zeroizing<[u8; 32]>,
        master: Zeroizing<[u8; 32]>,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Zeroizing<[u8; RESPONSE_BYTES]>, &'static str> {
        // Each stream has exactly one byte beyond its budget for rejection.
        // Even unexpected child output stays under a zeroizing owner.
        let mut output = Zeroizing::new([0; STDOUT_BYTES + 1]);
        let mut diagnostic = Zeroizing::new([0; STDERR_BYTES + 1]);
        let (mut output_bytes, mut diagnostic_bytes) = (0, 0);
        let mut credentials = Zeroizing::new([0; 96]);
        let (mut request_written, mut credentials_written) = (0, 0);
        let mut caller_seed = Some(caller_seed);
        let mut master = Some(master);
        let mut authorized = false;
        loop {
            check_control(deadline, cancelled)?;
            let status = self
                .child
                .as_mut()
                .ok_or("provider_process_exit")?
                .try_wait()
                .map_err(|_| "provider_process_io")?;
            if status.is_some_and(|status| !status.success()) {
                return Err("provider_process_exit");
            }
            let mut progress = read_once(&mut self.output, &mut output[..], &mut output_bytes)?;
            progress |= read_once(
                &mut self.diagnostic,
                &mut diagnostic[..],
                &mut diagnostic_bytes,
            )?;
            if output_bytes > STDOUT_BYTES || diagnostic_bytes > STDERR_BYTES {
                return Err("provider_process_output");
            }
            if diagnostic_bytes != 0 {
                return Err("provider_process_exit");
            }
            if !authorized && output_bytes >= CHALLENGE_LINE_BYTES {
                if output_bytes != CHALLENGE_LINE_BYTES || request_written != request.len() {
                    return Err("provider_process_challenge");
                }
                let challenge = parse_challenge(&output[..output_bytes], request)?;
                check_control(deadline, cancelled)?;
                let proof = policy.authorize(
                    caller_seed.take().ok_or("provider_process_challenge")?,
                    &challenge,
                )?;
                credentials[..64].copy_from_slice(proof.as_ref());
                drop(proof);
                credentials[64..]
                    .copy_from_slice(master.take().ok_or("provider_record_key_invalid")?.as_ref());
                authorized = true;
                check_control(deadline, cancelled)?;
            }
            if let Some(input) = &mut self.input {
                if request_written < request.len() {
                    progress |= write_once(input, request, &mut request_written)?;
                } else if authorized {
                    progress |= write_once(input, &credentials[..], &mut credentials_written)?;
                    if credentials_written == credentials.len() {
                        self.input.take();
                        credentials.zeroize();
                    }
                }
            }
            if status.is_some() && self.output.is_none() && self.diagnostic.is_none() {
                if !authorized
                    || credentials_written != credentials.len()
                    || output_bytes != STDOUT_BYTES
                {
                    return Err("provider_process_output");
                }
                check_control(deadline, cancelled)?;
                let mut response = Zeroizing::new([0; RESPONSE_BYTES]);
                response.copy_from_slice(&output[CHALLENGE_LINE_BYTES..STDOUT_BYTES]);
                return Ok(response);
            }
            if !progress {
                self.wait_for_io(
                    request_written < request.len() || (authorized && self.input.is_some()),
                    deadline,
                )?;
            }
        }
    }

    fn wait_for_io(&self, writing: bool, deadline: Instant) -> Result<(), &'static str> {
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(MAX_POLL_WAIT);
        let input = self.input.as_ref().filter(|_| writing);
        let output = self.output.as_ref();
        let diagnostic = self.diagnostic.as_ref();
        // Fixed descriptor arrays avoid per-poll allocation and ignore EOF
        // descriptors completely, whose permanent HUP would otherwise spin.
        match (input, output, diagnostic) {
            (Some(input), Some(output), Some(diagnostic)) => poll_ready(
                [
                    PollFd::new(input.as_fd(), PollFlags::POLLOUT),
                    PollFd::new(output.as_fd(), PollFlags::POLLIN),
                    PollFd::new(diagnostic.as_fd(), PollFlags::POLLIN),
                ],
                timeout,
            ),
            (Some(input), Some(output), None) => poll_ready(
                [
                    PollFd::new(input.as_fd(), PollFlags::POLLOUT),
                    PollFd::new(output.as_fd(), PollFlags::POLLIN),
                ],
                timeout,
            ),
            (Some(input), None, Some(diagnostic)) => poll_ready(
                [
                    PollFd::new(input.as_fd(), PollFlags::POLLOUT),
                    PollFd::new(diagnostic.as_fd(), PollFlags::POLLIN),
                ],
                timeout,
            ),
            (None, Some(output), Some(diagnostic)) => poll_ready(
                [
                    PollFd::new(output.as_fd(), PollFlags::POLLIN),
                    PollFd::new(diagnostic.as_fd(), PollFlags::POLLIN),
                ],
                timeout,
            ),
            (Some(input), None, None) => {
                poll_ready([PollFd::new(input.as_fd(), PollFlags::POLLOUT)], timeout)
            }
            (None, Some(output), None) => {
                poll_ready([PollFd::new(output.as_fd(), PollFlags::POLLIN)], timeout)
            }
            (None, None, Some(diagnostic)) => poll_ready(
                [PollFd::new(diagnostic.as_fd(), PollFlags::POLLIN)],
                timeout,
            ),
            (None, None, None) => {
                std::thread::sleep(timeout);
                Ok(())
            }
        }
    }

    pub(super) fn cleanup(&mut self) -> Result<(), &'static str> {
        self.input.take();
        self.output.take();
        self.diagnostic.take();
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        match child.try_wait() {
            Ok(Some(_)) => {}
            _ => match child.kill() {
                Ok(()) => {
                    child.wait().map_err(|_| "provider_process_cleanup")?;
                }
                Err(_) => match child.try_wait() {
                    Ok(Some(_)) => {}
                    _ => return Err("provider_process_cleanup"),
                },
            },
        }
        self.child.take();
        Ok(())
    }
}

impl Drop for ProviderChild {
    fn drop(&mut self) {
        // Explicit normal cleanup reports failure. This same direct owner is
        // retried only as an unwind/destruction fallback, without panicking.
        let _ = self.cleanup();
    }
}

pub(super) fn parse_challenge(
    line: &[u8],
    request: &[u8; REQUEST_BYTES],
) -> Result<[u8; CALL_CHALLENGE_BYTES], &'static str> {
    if line.len() != CHALLENGE_LINE_BYTES
        || !line.starts_with(CHALLENGE_PREFIX)
        || line[CHALLENGE_LINE_BYTES - 1] != b'\n'
    {
        return Err("provider_process_challenge");
    }
    let encoded = std::str::from_utf8(&line[CHALLENGE_PREFIX.len()..CHALLENGE_LINE_BYTES - 1])
        .map_err(|_| "provider_process_challenge")?;
    let challenge: [u8; CALL_CHALLENGE_BYTES] =
        parse_hex(encoded).ok_or("provider_process_challenge")?;
    if !bool::from(challenge[REQUEST_IN_CHALLENGE].ct_eq(request)) {
        return Err("provider_process_challenge");
    }
    Ok(challenge)
}

fn nonblocking(fd: &impl AsFd) -> Result<(), &'static str> {
    let flags = fcntl(fd, FcntlArg::F_GETFL).map_err(|_| "provider_process_io")?;
    fcntl(
        fd,
        FcntlArg::F_SETFL(OFlag::from_bits_truncate(flags) | OFlag::O_NONBLOCK),
    )
    .map(|_| ())
    .map_err(|_| "provider_process_io")
}

fn read_once<R: Read>(
    stream: &mut Option<R>,
    buffer: &mut [u8],
    received: &mut usize,
) -> Result<bool, &'static str> {
    let Some(reader) = stream else {
        return Ok(false);
    };
    if *received >= buffer.len() {
        return Err("provider_process_output");
    }
    match reader.read(&mut buffer[*received..]) {
        Ok(0) => {
            stream.take();
            Ok(true)
        }
        Ok(count) => {
            *received += count;
            Ok(true)
        }
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
            Ok(false)
        }
        Err(_) => Err("provider_process_io"),
    }
}

fn write_once(
    writer: &mut impl Write,
    bytes: &[u8],
    sent: &mut usize,
) -> Result<bool, &'static str> {
    match writer.write(&bytes[*sent..]) {
        Ok(0) => Err("provider_process_io"),
        Ok(count) => {
            *sent += count;
            Ok(true)
        }
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
            Ok(false)
        }
        Err(_) => Err("provider_process_io"),
    }
}

fn poll_ready<const N: usize>(
    mut descriptors: [PollFd<'_>; N],
    timeout: Duration,
) -> Result<(), &'static str> {
    // PollTimeout has millisecond precision. A sub-ms tail is slept within the
    // original budget instead of rounding up or spinning on a zero timeout.
    if timeout < Duration::from_millis(1) {
        std::thread::sleep(timeout);
        return Ok(());
    }
    let timeout = PollTimeout::try_from(timeout).map_err(|_| "provider_process_io")?;
    match poll(&mut descriptors, timeout) {
        Ok(_) => {
            for descriptor in descriptors {
                let ready = descriptor.revents().ok_or("provider_process_io")?;
                if ready.contains(PollFlags::POLLNVAL) {
                    return Err("provider_process_io");
                }
            }
            Ok(())
        }
        Err(Errno::EINTR) => Ok(()),
        Err(_) => Err("provider_process_io"),
    }
}
