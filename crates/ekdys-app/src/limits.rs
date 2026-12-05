//! Serialized application and outbound budgets; inbound transport limits are separate.

pub const MAX_APPLICATION_STATE_BYTES: usize = 20 * 1024;
pub const MAX_VIEW_BYTES: usize = 20 * 1024;
pub const MAX_APPLICATION_OUTPUT_BYTES: usize = 44 * 1024;
