//! CLI-owned application modules; not a released client SDK.
#[cfg(unix)]
pub mod gui;
#[cfg(unix)]
mod gui_channel;
#[cfg(any(unix, test))]
mod gui_frames;
pub mod host;
pub mod package_release;
pub mod packages;
#[cfg(unix)]
pub mod peers;
#[cfg(any(unix, all(windows, test)))]
mod plugin_library;
#[cfg(unix)]
mod tcp;

mod https;
pub mod server_profile;
#[cfg(unix)]
pub mod servers;

pub const PACKAGE_OPERATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
