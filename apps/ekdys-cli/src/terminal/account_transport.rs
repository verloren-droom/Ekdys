//! Native custody for the CLI’s encrypted account channel.

use ekdys_cli::{
    account_channel::{Transport, open_cipher},
    gui::account::Decisions,
    server_channel::LocalCipher,
};
use std::path::Path;

#[cfg(unix)]
#[path = "account_transport/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "account_transport/windows.rs"]
mod platform;

pub(super) fn with_channel(
    expected: &str,
    run: impl FnOnce(&LocalCipher, &mut dyn Transport) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    ekdys_cli::account_channel::validate_binding(expected)?;
    super::private_channel::with_channel(false, |channel| {
        let cipher = open_cipher(expected, channel)?;
        run(&cipher, channel)
    })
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
