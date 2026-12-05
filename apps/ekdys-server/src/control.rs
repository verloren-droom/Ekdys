//! Bounded Unix control input, interrupted by the background owners' EOF signals.

use nix::{
    errno::Errno,
    sys::{
        select::{FD_SETSIZE, FdSet, select},
        time::TimeVal,
    },
    unistd::read,
};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use zeroize::{Zeroize, Zeroizing};

#[cfg(feature = "sqlcipher")]
use nix::sys::stat::{SFlag, fstat};

#[cfg(test)]
mod tests;

const MAX_LINE_BYTES: usize = 256;
const MAX_OWNERS: usize = 3;

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ControlRead {
    Line(String),
    Eof,
    OwnerExited,
}

pub(super) struct ControlInput<Fd: AsFd> {
    input: Fd,
    buffered: Zeroizing<[u8; MAX_LINE_BYTES]>,
    start: usize,
    end: usize,
}

enum Ready {
    Input,
    OwnerExited,
    None,
}

impl<Fd: AsFd> ControlInput<Fd> {
    pub(super) fn new(input: Fd) -> Self {
        Self {
            input,
            buffered: Zeroizing::new([0; MAX_LINE_BYTES]),
            start: 0,
            end: 0,
        }
    }

    /// Supervision has ended; erase any prefetched secret before joining
    /// background work, which can take longer than dropping this input owner.
    pub(super) fn clear_buffer(&mut self) {
        self.buffered.zeroize();
        self.start = 0;
        self.end = 0;
    }

    /// Each background owner has one write endpoint. EOF on any of them
    /// endpoint stops management without a reader thread or periodic timeout.
    fn ready(&self, owners: &[BorrowedFd<'_>], wait: bool) -> Result<Ready, &'static str> {
        if owners.len() > MAX_OWNERS {
            return Err("control_io");
        }
        let input = self.input.as_fd();
        // nix asserts this boundary when inserting descriptors. Reject an
        // unsupported inherited descriptor explicitly instead of panicking.
        if std::iter::once(input)
            .chain(owners.iter().copied())
            .any(|fd| !usize::try_from(fd.as_raw_fd()).is_ok_and(|fd| fd < FD_SETSIZE))
        {
            return Err("control_io");
        }
        loop {
            // select can alter both its sets and timeout on interruption, so
            // rebuild them before every retry. Unlike macOS poll, it also
            // supports terminal and /dev/null control inputs.
            let mut readable = FdSet::new();
            readable.insert(input);
            for owner in owners {
                readable.insert(*owner);
            }
            let mut zero = TimeVal::new(0, 0);
            match select(
                None,
                Some(&mut readable),
                None,
                None,
                if wait { None } else { Some(&mut zero) },
            ) {
                Ok(_) => {
                    // Exit always takes precedence over input, including
                    // commands already prefetched into the fixed buffer.
                    if owners.iter().any(|owner| readable.contains(*owner)) {
                        return Ok(Ready::OwnerExited);
                    }
                    if readable.contains(input) {
                        return Ok(Ready::Input);
                    }
                    if !wait {
                        return Ok(Ready::None);
                    }
                }
                Err(Errno::EINTR) => {}
                Err(_) => return Err("control_io"),
            }
        }
    }

    fn owner_exited(&self, owners: &[BorrowedFd<'_>]) -> Result<bool, &'static str> {
        if owners.is_empty() {
            return Ok(false);
        }
        Ok(matches!(self.ready(owners, false)?, Ready::OwnerExited))
    }

    /// Production key supply must use an inherited FIFO input descriptor, not
    /// a terminal, regular file, or socket. Keep this check separate so the
    /// framing and cancellation reader can also be exercised with owned sockets.
    #[cfg(feature = "sqlcipher")]
    pub(super) fn require_pipe(&self) -> Result<(), &'static str> {
        if ekdys_server::current::files::active().is_some() {
            ekdys_executor::local_channel::LocalChannel::new(self.input.as_fd())?;
            return Ok(());
        }
        let status = fstat(&self.input).map_err(|_| "storage_root_unavailable")?;
        if SFlag::from_bits_truncate(status.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
            return Err("storage_root_requires_pipe");
        }
        Ok(())
    }

    /// Consume exactly one binary wrapping root from the existing input owner.
    /// A preceding command may already have prefetched some or all of it;
    /// following management bytes must remain available to the line reader.
    #[cfg(feature = "sqlcipher")]
    pub(super) fn read_storage_root(
        &mut self,
        owners: &[BorrowedFd<'_>],
    ) -> Result<Option<Zeroizing<[u8; 32]>>, &'static str> {
        self.read_secret_frame(owners)
    }

    /// Reuse the one input owner and its prefetched secret buffer for each
    /// fixed-size provider response; following control bytes remain unread.
    #[cfg(feature = "sqlcipher")]
    pub(super) fn read_secret_frame<const BYTES: usize>(
        &mut self,
        owners: &[BorrowedFd<'_>],
    ) -> Result<Option<Zeroizing<[u8; BYTES]>>, &'static str> {
        let mut frame = Zeroizing::new([0; BYTES]);
        Ok(self
            .read_secret_bytes(&mut *frame, owners)?
            .then_some(frame))
    }

    #[cfg(feature = "sqlcipher")]
    pub(super) fn read_secret_bytes(
        &mut self,
        frame: &mut [u8],
        owners: &[BorrowedFd<'_>],
    ) -> Result<bool, &'static str> {
        let mut length = 0;
        loop {
            if self
                .owner_exited(owners)
                .map_err(|_| "storage_root_unavailable")?
            {
                return Ok(false);
            }
            if length == frame.len() {
                return Ok(true);
            }
            if self.start != self.end {
                let count = (self.end - self.start).min(frame.len() - length);
                frame[length..length + count]
                    .copy_from_slice(&self.buffered[self.start..self.start + count]);
                self.buffered[self.start..self.start + count].zeroize();
                self.start += count;
                length += count;
                continue;
            }
            match self
                .ready(owners, true)
                .map_err(|_| "storage_root_unavailable")?
            {
                Ready::OwnerExited => return Ok(false),
                Ready::Input => {}
                Ready::None => unreachable!("blocking select has no readiness timeout"),
            }
            let result = read(&self.input, &mut frame[length..]);
            // Also prioritize an owner that exited while the input was being
            // consumed, including before reporting EOF or an I/O failure.
            if self
                .owner_exited(owners)
                .map_err(|_| "storage_root_unavailable")?
            {
                return Ok(false);
            }
            match result {
                Ok(0) => return Err("invalid_storage_root"),
                Ok(count) => length += count,
                Err(Errno::EINTR | Errno::EAGAIN) => {}
                Err(_) => return Err("storage_root_unavailable"),
            }
        }
    }

    pub(super) fn read_line(
        &mut self,
        owners: &[BorrowedFd<'_>],
    ) -> Result<ControlRead, &'static str> {
        let mut line = Zeroizing::new([0; MAX_LINE_BYTES]);
        let mut length = 0;
        loop {
            if self.owner_exited(owners)? {
                return Ok(ControlRead::OwnerExited);
            }
            // The budget includes a newline, so this partial line cannot fit.
            if length == MAX_LINE_BYTES {
                return Err("control_too_large");
            }
            if self.start != self.end {
                let available = &self.buffered[self.start..self.end];
                let count = available
                    .iter()
                    .position(|byte| *byte == b'\n')
                    .map_or(available.len(), |index| index + 1);
                if length + count > MAX_LINE_BYTES {
                    return Err("control_too_large");
                }
                let complete = available[count - 1] == b'\n';
                line[length..length + count].copy_from_slice(&available[..count]);
                self.buffered[self.start..self.start + count].zeroize();
                self.start += count;
                length += count;
                if complete {
                    if self.owner_exited(owners)? {
                        return Ok(ControlRead::OwnerExited);
                    }
                    return std::str::from_utf8(&line[..length])
                        .map(|value| ControlRead::Line(value.trim().to_owned()))
                        .map_err(|_| "invalid_control");
                }
                continue;
            }
            match self.ready(owners, true)? {
                Ready::OwnerExited => return Ok(ControlRead::OwnerExited),
                Ready::Input => {}
                Ready::None => unreachable!("blocking select has no readiness timeout"),
            }
            match read(&self.input, &mut self.buffered[..]) {
                Ok(0) => {
                    if self.owner_exited(owners)? {
                        return Ok(ControlRead::OwnerExited);
                    }
                    return if length == 0 {
                        Ok(ControlRead::Eof)
                    } else {
                        Err("control_truncated")
                    };
                }
                Ok(count) => {
                    self.start = 0;
                    self.end = count;
                }
                Err(Errno::EINTR | Errno::EAGAIN) => {}
                Err(_) => return Err("control_io"),
            }
        }
    }
}
