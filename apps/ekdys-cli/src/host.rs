//! Local plugin actions and widget sessions; Host remains the authority.
mod action;
pub mod clipboard;
pub mod media;
pub mod peers;
pub mod plugins;
pub mod widget;

pub use action::execute_authorized;
pub use ekdys_app::CallError;
