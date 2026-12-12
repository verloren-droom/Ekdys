//! Native custody for the CLI’s encrypted account channel.

use std::{
    io::{Read, Write},
    time::Instant,
};

pub(super) fn with_channel<T>(
    run: impl FnOnce(&mut dyn Transport) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        let input = std::io::stdin();
        run(&mut ekdys_executor::local_channel::LocalChannel::new(
            input.as_fd(),
        )?)
    }
    #[cfg(windows)]
    run(&mut windows::Channel::stdio()?)
}

pub(super) trait Transport: Read + Write {
    fn started(&self) -> Instant;
    fn deadline(&self) -> Instant;
    fn set_deadline(&mut self, deadline: Instant);
    fn peer_is_idle(&self) -> bool;
}

#[cfg(unix)]
impl Transport for ekdys_executor::local_channel::LocalChannel<'_> {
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
        self.peer_is_idle()
    }
}

#[cfg(windows)]
mod windows;
