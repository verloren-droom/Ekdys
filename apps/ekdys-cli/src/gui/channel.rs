//! Anonymous pipe frames with one absolute deadline, including partial I/O.
use crate::gui_frames;
use nix::{
    fcntl::{FcntlArg, FdFlag, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
    sys::stat::{SFlag, fstat},
    unistd::dup,
};
use serde_json::Value;
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::AsFd,
    time::{Duration, Instant},
};

pub(super) use crate::gui_frames::MAX_RESPONSE;

pub(super) struct Channel {
    input: File,
    output: File,
}

fn wait(fd: impl AsFd, writing: bool, deadline: Option<Instant>) -> Result<(), &'static str> {
    loop {
        let timeout = match deadline {
            Some(deadline) => PollTimeout::try_from(
                deadline
                    .checked_duration_since(Instant::now())
                    .ok_or("gui_deadline_exceeded")?,
            )
            .map_err(|_| "gui_deadline_exceeded")?,
            None => PollTimeout::NONE,
        };
        let mut fds = [PollFd::new(
            fd.as_fd(),
            if writing {
                PollFlags::POLLOUT
            } else {
                PollFlags::POLLIN
            },
        )];
        match poll(&mut fds, timeout) {
            Ok(0) => return Err("gui_deadline_exceeded"),
            Ok(_) => return Ok(()),
            Err(nix::errno::Errno::EINTR) => continue,
            Err(_) => return Err("gui_channel_failed"),
        }
    }
}

impl Channel {
    pub(super) fn stdio() -> Result<Self, &'static str> {
        // File performs unbuffered I/O. Stdin's internal read-ahead buffer could
        // consume a body while polling the descriptor later waits for new data.
        let input = File::from(dup(io::stdin()).map_err(|_| "gui_channel_failed")?);
        let output = File::from(dup(io::stdout()).map_err(|_| "gui_channel_failed")?);
        let channel = Self { input, output };
        for fd in [channel.input.as_fd(), channel.output.as_fd()] {
            let stat = fstat(fd).map_err(|_| "gui_private_pipes_required")?;
            if SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
                return Err("gui_private_pipes_required");
            }
            let flags = fcntl(fd, FcntlArg::F_GETFL).map_err(|_| "gui_channel_failed")?;
            fcntl(
                fd,
                FcntlArg::F_SETFL(OFlag::from_bits_truncate(flags) | OFlag::O_NONBLOCK),
            )
            .map_err(|_| "gui_channel_failed")?;
            fcntl(fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).map_err(|_| "gui_channel_failed")?;
        }
        Ok(channel)
    }

    pub(super) fn read(
        &self,
        bytes: &mut [u8],
        deadline: Option<Instant>,
    ) -> Result<bool, &'static str> {
        let mut read = 0;
        while read < bytes.len() {
            wait(&self.input, false, deadline)?;
            match (&self.input).read(&mut bytes[read..]) {
                Ok(0) if read == 0 => return Ok(false),
                Ok(0) => return Err("gui_frame_truncated"),
                Ok(count) => read += count,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(_) => return Err("gui_channel_failed"),
            }
        }
        Ok(true)
    }

    pub(super) fn receive(
        &mut self,
        timeout: Duration,
        large_result: bool,
    ) -> Result<Option<(String, Instant)>, &'static str> {
        gui_frames::receive(timeout, large_result, |buffer, deadline| {
            self.read(buffer, deadline)
        })
    }

    pub(super) fn read_text(
        &self,
        length: usize,
        deadline: Instant,
    ) -> Result<String, &'static str> {
        String::from_utf8(self.read_bytes(length, deadline)?).map_err(|_| "gui_frame_invalid")
    }

    pub(super) fn read_bytes(
        &self,
        length: usize,
        deadline: Instant,
    ) -> Result<Vec<u8>, &'static str> {
        let mut bytes = vec![0; length];
        if !self.read(&mut bytes, Some(deadline))? {
            return Err("gui_frame_truncated");
        }
        Ok(bytes)
    }

    /// Installation must abort before publication if the local owner closes.
    pub(super) fn input_is_idle(&self) -> bool {
        let mut fds = [PollFd::new(self.input.as_fd(), PollFlags::POLLIN)];
        matches!(poll(&mut fds, PollTimeout::ZERO), Ok(0))
    }

    pub(super) fn send(&self, value: &Value, deadline: Instant) -> Result<(), &'static str> {
        let frame = gui_frames::encode(value)?;
        let mut written = 0;
        while written < frame.len() {
            wait(&self.output, true, Some(deadline))?;
            match (&self.output).write(&frame[written..]) {
                Ok(0) => return Err("gui_channel_failed"),
                Ok(count) => written += count,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(_) => return Err("gui_channel_failed"),
            }
        }
        (&self.output).flush().map_err(|_| "gui_channel_failed")
    }
}
