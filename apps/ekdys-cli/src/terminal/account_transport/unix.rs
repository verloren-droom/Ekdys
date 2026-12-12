use super::{Decisions, Transport};
use ekdys_cli::gui::SharedDecisions;
use ekdys_executor::local_channel::LocalChannel;
use std::{os::fd::AsFd, path::Path, time::Instant};

pub(super) fn with_channel<T>(
    run: impl FnOnce(&mut dyn Transport) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let input = std::io::stdin();
    run(&mut LocalChannel::new(input.as_fd())?)
}

pub(super) fn with_decisions<T>(
    library: &Path,
    run: impl FnOnce(&dyn Decisions) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let keeper = std::io::stderr();
    let store = SharedDecisions::new(library, keeper.as_fd())?;
    run(&store)
}

impl Transport for LocalChannel<'_> {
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
