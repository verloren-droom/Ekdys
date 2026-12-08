//! Bounded, content-free observations shared by the listener and I/O owners.

use crate::timing::Timing;
use serde::Serialize;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Metrics(
    Arc<Mutex<Snapshot>>,
    #[cfg(test)] super::trace::RequestTrace,
);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Snapshot {
    pub tcp_accepted: u64,
    pub connection_limit_rejected: u64,
    pub network_policy_rejected: u64,
    pub accept_rate_rejected: u64,
    pub spawn_failed: u64,
    pub connection_failed: u64,
    pub tls_failed: u64,
    pub http_rejected: u64,
    pub login_rate_rejected: u64,
    pub websocket_opened: u64,
    pub message_rate_rejected: u64,
    pub inbound_byte_rate_rejected: u64,
    pub input_received: u64,
    pub input_enqueued: u64,
    /// Wait cycles before parsing another message; not rejected requests.
    pub input_backpressure: u64,
    pub input_queue_full: u64,
    pub input_queue_disconnected: u64,
    pub connect_queue_full: u64,
    pub connect_queue_disconnected: u64,
    pub data_write_failed: u64,
    pub tls_handshake: Timing,
    pub data_write: Timing,
}

impl Metrics {
    #[cfg(test)]
    pub(crate) fn trace(&self) -> &super::trace::RequestTrace {
        &self.1
    }

    pub fn snapshot(&self) -> Snapshot {
        *self.0.lock().expect("network metrics poisoned")
    }

    /// Update only numeric observations; callers finish I/O before taking this lock.
    pub(super) fn update(&self, observe: impl FnOnce(&mut Snapshot)) {
        observe(&mut self.0.lock().expect("network metrics poisoned"));
    }
}
