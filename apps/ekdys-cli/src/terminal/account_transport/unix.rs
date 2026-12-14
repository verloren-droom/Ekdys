use super::Decisions;
use ekdys_cli::gui::SharedDecisions;
use std::{os::fd::AsFd, path::Path};

pub(super) fn with_decisions<T>(
    library: &Path,
    run: impl FnOnce(&dyn Decisions) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let keeper = std::io::stderr();
    let store = SharedDecisions::new(library, keeper.as_fd())?;
    run(&store)
}
