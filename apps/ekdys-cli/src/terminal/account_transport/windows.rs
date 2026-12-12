//! The Windows launcher passes two checked overlapped pipes to its direct child.

use super::{Decisions, Transport};
use ekdys_private::inherited_pipes::InheritedPipes;
use std::{
    io::{self, Read, Write},
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn with_channel<T>(
    run: impl FnOnce(&mut dyn Transport) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    run(&mut Channel::stdio()?)
}

pub(super) fn with_decisions<T>(
    _: &Path,
    _: impl FnOnce(&dyn Decisions) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    Err("gui_permission_state_unavailable")
}

struct Channel {
    pipes: InheritedPipes,
    started: Instant,
    deadline: Instant,
}

impl Channel {
    fn stdio() -> Result<Self, &'static str> {
        let started = Instant::now();
        Ok(Self {
            pipes: InheritedPipes::stdio_private().map_err(|_| "local_channel_required")?,
            started,
            deadline: started + Duration::from_secs(15),
        })
    }
}

impl Transport for Channel {
    fn started(&self) -> Instant {
        self.started
    }

    fn deadline(&self) -> Instant {
        self.deadline
    }

    fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    fn peer_is_idle(&self) -> bool {
        self.pipes.input_is_idle()
    }
}

impl Read for Channel {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.pipes.read(bytes, Some(self.deadline))
    }
}

impl Write for Channel {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.pipes.write(bytes, self.deadline)
    }

    fn flush(&mut self) -> io::Result<()> {
        if Instant::now() >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}
