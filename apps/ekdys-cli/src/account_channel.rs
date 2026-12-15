//! Confidential account protocol shared by the CLI and native application adapters.

mod frontend;
mod frontend_login;
mod frontend_registration;
mod frontend_session;
mod login;
mod management;
mod registration;
#[doc(hidden)]
pub mod server_frames;
#[cfg(unix)]
mod unix;

pub use frontend::{FrontendFrames, ReplyKind};
pub use frontend_login::{FrontendCredential, FrontendLogin, LoginTraffic};
pub use frontend_registration::{FrontendRegistration, RegistrationStep};
pub use frontend_session::FrontendSession;
#[cfg(unix)]
pub use login::run_registered;
pub use login::{PluginRuntime, PreparedLogin};
pub use management::manage;
#[cfg(unix)]
pub use management::manage_registered;
#[cfg(unix)]
#[doc(hidden)]
pub use registration::exchange;
pub use registration::register;

use crate::server_channel::LocalCipher;
use ekdys_core::encoding::parse_hex;
use std::{
    io::{Read, Write},
    path::PathBuf,
    time::Instant,
};

pub(super) type WorkerPath = fn() -> Result<PathBuf, &'static str>;

/// A trusted adapter owns both ends' admission and sets an absolute I/O budget.
pub trait Transport: Read + Write {
    fn started(&self) -> Instant;
    fn deadline(&self) -> Instant;
    fn set_deadline(&mut self, deadline: Instant);
    fn peer_is_idle(&self) -> bool;
}

pub fn validate_binding(expected: &str) -> Result<(), &'static str> {
    if parse_hex::<32>(expected).is_none_or(|value| value == [0; 32]) {
        return Err("server_arguments_invalid");
    }
    Ok(())
}

pub fn open_cipher(
    expected: &str,
    channel: &mut dyn Transport,
) -> Result<LocalCipher, &'static str> {
    LocalCipher::new(server_frames::read_root(channel)?, expected)
}
