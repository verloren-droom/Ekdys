//! Bounded CLI input and stable response endpoints with restored flags.

use nix::{
    errno::Errno,
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
    sys::stat::{SFlag, fstat},
    unistd::{read, write},
};
use std::{
    io,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(super) fn deadline(value: &str, started: Instant) -> Result<Instant, &'static str> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("invalid_provider_process_timeout");
    }
    let milliseconds = value
        .parse::<u64>()
        .ok()
        .filter(|value| (1..=5000).contains(value))
        .ok_or("invalid_provider_process_timeout")?;
    started
        .checked_add(Duration::from_millis(milliseconds))
        .ok_or("invalid_provider_process_timeout")
}

pub(super) fn read_input<const N: usize>(
    deadline: Instant,
) -> Result<Zeroizing<[u8; N]>, &'static str> {
    let input = io::stdin();
    if let Some(files) = ekdys_server::current::files::active() {
        use std::io::Read;
        files.check_until(deadline)?;
        let mut channel = ekdys_executor::local_channel::LocalChannel::new(input.as_fd())?;
        channel.deadline = deadline.min(files.deadline()?);
        let mut bytes = Zeroizing::new([0; N]);
        channel
            .read_exact(&mut *bytes)
            .map_err(|_| "provider_record_input_unavailable")?;
        let mut extra = Zeroizing::new([0; 1]);
        if channel
            .read(&mut *extra)
            .map_err(|_| "provider_record_input_unavailable")?
            != 0
        {
            return Err("invalid_provider_record_input");
        }
        files.check_until(deadline)?;
        return Ok(bytes);
    }
    let pipe = Nonblocking::pipe(input.as_fd(), "provider_record_input_requires_pipe")?;
    let result = (|| {
        let mut bytes = Zeroizing::new([0; N]);
        let mut suffix = Zeroizing::new([0; 1]);
        let mut received = 0;
        loop {
            remaining(deadline)?;
            let buffer = if received < bytes.len() {
                &mut bytes[received..]
            } else {
                &mut suffix[..]
            };
            match read(pipe.fd, buffer) {
                Ok(0) if received == bytes.len() => {
                    remaining(deadline)?;
                    return Ok(bytes);
                }
                Ok(0) => return Err("invalid_provider_record_input"),
                Ok(_) if received == bytes.len() => {
                    return Err("invalid_provider_record_input");
                }
                Ok(count) => received += count,
                Err(Errno::EINTR) => continue,
                Err(Errno::EAGAIN) => pipe.wait(PollFlags::POLLIN, deadline)?,
                Err(_) => return Err("provider_record_input_unavailable"),
            }
        }
    })();
    pipe.restore()?;
    result
}

/// Own only a CLOEXEC duplicate; keep the verified endpoint stable across fetch.
/// The launcher still owns stdout and the connected process's lifetime.
pub(super) struct SupplyOutput {
    fd: OwnedFd,
}

impl SupplyOutput {
    fn stdout() -> Result<Self, &'static str> {
        let fd = io::stdout()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|_| "provider_record_output_unavailable")?;
        Ok(Self { fd })
    }

    pub(super) fn pipe() -> Result<Self, &'static str> {
        let output = Self::stdout()?;
        if ekdys_server::current::files::active().is_some() {
            ekdys_executor::local_channel::LocalChannel::new(output.fd.as_fd())?;
            return Ok(output);
        }
        let status = fstat(&output.fd).map_err(|_| "provider_record_output_unavailable")?;
        if SFlag::from_bits_truncate(status.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
            return Err("provider_record_output_requires_pipe");
        }
        Ok(output)
    }

    pub(super) fn peer(
        identity: &ekdys_server::provider::peer::PeerIdentity,
    ) -> Result<Self, &'static str> {
        let output = Self::stdout()?;
        identity.validate(&output.fd)?;
        Ok(output)
    }

    pub(super) fn write_response(
        &self,
        bytes: &[u8; 192],
        deadline: Instant,
    ) -> Result<(), &'static str> {
        self.write_bytes(bytes, deadline)
    }

    pub(super) fn write_bytes(&self, bytes: &[u8], deadline: Instant) -> Result<(), &'static str> {
        let current = ekdys_server::current::files::active();
        let check = || {
            current
                .as_ref()
                .map_or(Ok(()), |files| files.check_until(deadline))
        };
        check()?;
        let stream = Nonblocking::new(self.fd.as_fd())?;
        let result = (|| {
            let mut sent = 0;
            while sent < bytes.len() {
                check()?;
                remaining(deadline)?;
                match write(stream.fd, &bytes[sent..]) {
                    Ok(0) => return Err("provider_record_output"),
                    Ok(count) => sent += count,
                    Err(Errno::EINTR) => continue,
                    Err(Errno::EAGAIN) => stream.wait(PollFlags::POLLOUT, deadline)?,
                    Err(_) => return Err("provider_record_output"),
                }
            }
            check()?;
            remaining(deadline).map(|_| ())
        })();
        stream.restore()?;
        result
    }
}

pub(super) fn report_error(error: &str) -> Result<(), &'static str> {
    // A failed diagnostic must not turn a failed command into an infinite
    // wait. One nonblocking write, no new deadline, retry or stdout fallback.
    let diagnostic = io::stderr();
    let stream = Nonblocking::new(diagnostic.as_fd())?;
    let mut line = [0; 1024];
    let result = if error.len() < line.len() {
        line[..error.len()].copy_from_slice(error.as_bytes());
        line[error.len()] = b'\n';
        match write(stream.fd, &line[..=error.len()]) {
            Ok(count) if count == error.len() + 1 => Ok(()),
            _ => Err("provider_process_diagnostic"),
        }
    } else {
        Err("provider_process_diagnostic")
    };
    stream.restore()?;
    result
}

fn remaining(deadline: Instant) -> Result<Duration, &'static str> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or("provider_process_timeout")
}

struct Nonblocking<'a> {
    fd: BorrowedFd<'a>,
    original_flags: OFlag,
    restore_needed: bool,
}

impl<'a> Nonblocking<'a> {
    fn pipe(fd: BorrowedFd<'a>, requires_pipe: &'static str) -> Result<Self, &'static str> {
        let status = fstat(fd).map_err(|_| "provider_process_io")?;
        if SFlag::from_bits_truncate(status.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
            return Err(requires_pipe);
        }
        Self::new(fd)
    }

    fn new(fd: BorrowedFd<'a>) -> Result<Self, &'static str> {
        let original_flags = OFlag::from_bits_retain(
            fcntl(fd, FcntlArg::F_GETFL).map_err(|_| "provider_process_io")?,
        );
        let stream = Self {
            fd,
            original_flags,
            restore_needed: !original_flags.contains(OFlag::O_NONBLOCK),
        };
        if stream.restore_needed {
            // Retain the owner before mutation so destruction can also restore
            // flags when an explicit operation fails or unwinds.
            fcntl(fd, FcntlArg::F_SETFL(original_flags | OFlag::O_NONBLOCK))
                .map_err(|_| "provider_process_io")?;
        }
        Ok(stream)
    }

    fn restore(mut self) -> Result<(), &'static str> {
        self.restore_flags()
    }

    fn restore_flags(&mut self) -> Result<(), &'static str> {
        if self.restore_needed {
            fcntl(self.fd, FcntlArg::F_SETFL(self.original_flags))
                .map_err(|_| "provider_process_io")?;
            self.restore_needed = false;
        }
        Ok(())
    }

    fn wait(&self, events: PollFlags, deadline: Instant) -> Result<(), &'static str> {
        let timeout = remaining(deadline)?;
        if timeout < Duration::from_millis(1) {
            std::thread::sleep(timeout);
            return Ok(());
        }
        let timeout = PollTimeout::try_from(timeout).map_err(|_| "provider_process_io")?;
        let mut descriptors = [PollFd::new(self.fd, events)];
        match poll(&mut descriptors, timeout) {
            Ok(_) => {
                if descriptors[0]
                    .revents()
                    .ok_or("provider_process_io")?
                    .contains(PollFlags::POLLNVAL)
                {
                    return Err("provider_process_io");
                }
                Ok(())
            }
            Err(Errno::EINTR) => Ok(()),
            Err(_) => Err("provider_process_io"),
        }
    }
}

impl Drop for Nonblocking<'_> {
    fn drop(&mut self) {
        // Normal restoration reports failure; destruction is only fallback.
        let _ = self.restore_flags();
    }
}
