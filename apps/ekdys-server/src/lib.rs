//! Trusted server composition for bootstrap, authorization, storage and TLS/WSS.
//! Current network scope is loopback with reviewed first-party packages.
#[cfg(unix)]
pub mod accounts;
pub mod actor;
pub mod authorization;
pub mod bootstrap;
pub mod connections;
#[cfg(unix)]
pub mod current;
mod encoding;
#[cfg(test)]
#[path = "engine-test-harness.rs"]
pub mod engine;
#[cfg(not(test))]
pub use ekdys_app::engine;
pub use ekdys_app::{CallError, Policy, subjects};
mod limits;
pub mod net;
#[cfg(unix)]
pub mod package_publication;
#[cfg(any(unix, windows))]
pub mod pipe_input;
#[cfg(unix)]
mod private_file;
#[cfg(unix)]
pub mod provider;
pub mod queue;
pub mod startup_config;
pub use ekdys_app::timing;

pub use ekdys_app::CallError as ServerError;
pub use encoding::SignatureProof;

#[cfg(test)]
mod test_support;

use std::sync::{Arc, atomic::AtomicBool};
use std::time::Instant;
use zeroize::Zeroizing;

pub enum Command {
    #[cfg(unix)]
    AccountData(accounts::users::AccountData),
    Connect {
        subject: u8,
        connection: u64,
        /// Own serialized frames until the network transfers them to WebSocket.
        outbound: queue::Sender<Zeroizing<String>>,
        close: Arc<AtomicBool>,
        expires: Instant,
    },
    Input {
        subject: u8,
        connection: u64,
        /// Clear our inbound copy on processing, rejection or queue discard.
        text: Zeroizing<String>,
        deadline: Instant,
    },
    Disconnected {
        subject: u8,
        connection: u64,
    },
}

/// The request owner supplies its original deadline; inactive local reference
/// paths keep their existing behavior without a network dependency.
pub(crate) fn check_current(deadline: std::time::Instant) -> Result<(), &'static str> {
    #[cfg(unix)]
    if let Some(files) = current::files::active() {
        return files.check_until(deadline);
    }
    let _ = deadline;
    Ok(())
}
