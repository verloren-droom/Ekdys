//! Outbound transport budget; application budgets have one shared owner.
#[cfg(test)]
pub use ekdys_app::limits::{
    MAX_APPLICATION_OUTPUT_BYTES, MAX_APPLICATION_STATE_BYTES, MAX_VIEW_BYTES,
};
pub(crate) const MAX_OUTBOUND_MESSAGE_BYTES: usize = 24 * 1024;
