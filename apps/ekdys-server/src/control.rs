//! Bounded management commands and secret frames on the original input owner.

use std::io;
use zeroize::{Zeroize, Zeroizing};

#[cfg(unix)]
mod unix;

#[cfg(test)]
mod framing_tests;
#[cfg(all(test, unix))]
mod tests;

const MAX_LINE_BYTES: usize = 256;

pub(super) trait InputSource {
    type Owner<'a>;

    /// A simultaneous owner exit takes precedence over input readiness.
    fn ready(&self, owners: &[Self::Owner<'_>], wait: bool) -> Result<Ready, &'static str>;
    fn read(&self, bytes: &mut [u8]) -> io::Result<usize>;
    #[cfg(feature = "sqlcipher")]
    fn require_secret_source(&self) -> Result<(), &'static str>;
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ControlRead {
    Line(String),
    Eof,
    OwnerExited,
}

pub(super) struct ControlInput<I: InputSource> {
    input: I,
    buffered: Zeroizing<[u8; MAX_LINE_BYTES]>,
    start: usize,
    end: usize,
}

pub(super) enum Ready {
    Input,
    OwnerExited,
    None,
}

impl<I: InputSource> ControlInput<I> {
    pub(super) fn new(input: I) -> Self {
        Self {
            input,
            buffered: Zeroizing::new([0; MAX_LINE_BYTES]),
            start: 0,
            end: 0,
        }
    }

    #[cfg(feature = "sqlcipher")]
    pub(super) fn require_secret_source(&self) -> Result<(), &'static str> {
        self.input.require_secret_source()
    }

    /// Supervision has ended; erase any prefetched secret before joining
    /// background work, which can take longer than dropping this input owner.
    pub(super) fn clear_buffer(&mut self) {
        self.buffered.zeroize();
        self.start = 0;
        self.end = 0;
    }

    fn owner_exited(&self, owners: &[I::Owner<'_>]) -> Result<bool, &'static str> {
        if owners.is_empty() {
            return Ok(false);
        }
        Ok(matches!(
            self.input.ready(owners, false)?,
            Ready::OwnerExited
        ))
    }

    /// Reuse the one input owner and its prefetched secret buffer for each
    /// fixed-size provider response; following control bytes remain unread.
    #[cfg(any(feature = "sqlcipher", test))]
    pub(super) fn read_secret_frame<const BYTES: usize>(
        &mut self,
        owners: &[I::Owner<'_>],
    ) -> Result<Option<Zeroizing<[u8; BYTES]>>, &'static str> {
        let mut frame = Zeroizing::new([0; BYTES]);
        Ok(self
            .read_secret_bytes(&mut *frame, owners)?
            .then_some(frame))
    }

    #[cfg(any(feature = "sqlcipher", test))]
    pub(super) fn read_secret_bytes(
        &mut self,
        frame: &mut [u8],
        owners: &[I::Owner<'_>],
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
                .input
                .ready(owners, true)
                .map_err(|_| "storage_root_unavailable")?
            {
                Ready::OwnerExited => return Ok(false),
                Ready::Input => {}
                Ready::None => return Err("storage_root_unavailable"),
            }
            let result = self.input.read(&mut frame[length..]);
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
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(_) => return Err("storage_root_unavailable"),
            }
        }
    }

    pub(super) fn read_line(
        &mut self,
        owners: &[I::Owner<'_>],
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
            match self.input.ready(owners, true)? {
                Ready::OwnerExited => return Ok(ControlRead::OwnerExited),
                Ready::Input => {}
                Ready::None => return Err("control_io"),
            }
            match self.input.read(&mut self.buffered[..]) {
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
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(_) => return Err("control_io"),
            }
        }
    }
}
