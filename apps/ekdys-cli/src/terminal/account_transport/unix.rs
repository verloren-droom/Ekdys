use super::{Decisions, Transport};
use ekdys_cli::gui::SharedDecisions;
use ekdys_executor::local_channel::LocalChannel;
use std::{os::fd::AsFd, path::Path};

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
