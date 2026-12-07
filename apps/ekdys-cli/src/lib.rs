//! CLI-owned application modules; not a released client SDK.
#[cfg(unix)]
pub mod gui;
#[cfg(any(unix, test))]
mod gui_frames;
pub mod host;
#[cfg(unix)]
pub mod packages;
#[cfg(unix)]
pub mod peers;
#[cfg(unix)]
mod tcp;

#[cfg(unix)]
mod https;
#[cfg(unix)]
pub mod servers;
