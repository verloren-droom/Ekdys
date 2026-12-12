//! CLI-owned application modules; not a released client SDK.
#[cfg(any(unix, windows))]
pub mod account_channel;
#[cfg(any(unix, windows))]
pub mod gui;
#[cfg(any(unix, windows))]
mod gui_channel;
#[cfg(any(unix, windows, test))]
mod gui_frames;
pub mod host;
pub mod package_release;
pub mod packages;
#[cfg(unix)]
pub mod peers;
#[cfg(any(unix, windows))]
mod plugin_library;
#[cfg(unix)]
mod tcp;

mod https;
#[cfg(any(unix, windows))]
pub mod server_channel;
pub mod server_profile;
#[cfg(unix)]
pub mod servers;

pub const PACKAGE_OPERATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
