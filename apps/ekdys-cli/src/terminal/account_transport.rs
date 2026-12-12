//! Native custody for the CLI’s encrypted account channel.

use ekdys_cli::gui::account::Decisions;
use std::{
    io::{Read, Write},
    path::Path,
    time::Instant,
};

#[cfg(unix)]
#[path = "account_transport/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "account_transport/windows.rs"]
mod platform;

pub(super) fn with_channel<T>(
    run: impl FnOnce(&mut dyn Transport) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    platform::with_channel(run)
}

pub(super) fn with_decisions<T>(
    protected: bool,
    library: Option<&Path>,
    run: impl FnOnce(Option<&dyn Decisions>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    if protected {
        platform::with_decisions(library.ok_or("plugin_library_path_invalid")?, |store| {
            run(Some(store))
        })
    } else {
        run(None)
    }
}

pub(super) trait Transport: Read + Write {
    fn started(&self) -> Instant;
    fn deadline(&self) -> Instant;
    fn set_deadline(&mut self, deadline: Instant);
    fn peer_is_idle(&self) -> bool;
}
