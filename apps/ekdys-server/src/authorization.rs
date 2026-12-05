//! Management proofs and persistent authorization; Host owns runtime grants.
pub mod control;
pub mod policy;
pub mod sealed;
#[cfg(unix)]
pub mod state;
