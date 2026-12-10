//! Bounded confidential envelopes and private Unix file transactions.
//! Callers retain identity, freshness, authorization and lifecycle authority.
pub mod envelope;
pub mod files;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod inherited_pipes;
#[cfg(unix)]
pub mod publication;
pub mod stream;
#[cfg(unix)]
pub mod terminal;
