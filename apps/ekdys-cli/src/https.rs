//! The shared verified HTTPS implementation; no separate CLI transport.
pub(crate) use ekdys_peer::https::*;

#[cfg(all(test, target_os = "linux"))]
mod tests;
