//! Outbound transport budget; application budgets have one shared owner.
#[cfg(all(test, feature = "sqlcipher"))]
pub use ekdys_app::limits::DEFAULT_FILE_TRANSFER_BYTES;
#[cfg(test)]
pub use ekdys_app::limits::{
    MAX_APPLICATION_OUTPUT_BYTES, MAX_APPLICATION_STATE_BYTES, MAX_VIEW_BYTES,
};
pub(crate) const MAX_OUTBOUND_MESSAGE_BYTES: usize = 24 * 1024;
