//! Resolve the deployment's optional overrides once, before starting listeners.
use crate::connections;
use ekdys_peer::account::management::RuntimePolicy;
use serde::{Deserialize, Deserializer, de};
use std::num::NonZeroU32;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeLimits {
    #[serde(flatten)]
    pub connections: connections::Limits,
    pub(super) logins_per_second: NonZeroU32,
    pub(super) messages_per_second: NonZeroU32,
    pub(super) inbound_bytes_per_second: NonZeroU32,
    pub actor_queue: NonZeroU32,
    pub selection_workers: NonZeroU32,
    pub(super) outbound_queue: NonZeroU32,
}

impl RuntimeLimits {
    pub fn resolve(policy: RuntimePolicy) -> Result<Self, &'static str> {
        policy.validate()?;
        let parallelism = connections::parallelism();
        // Blocking I/O spends most of its lifetime waiting. Cover at least
        // the default admission window, even on a single CPU.
        let window = NonZeroU32::new(ekdys_peer::admission::DEFAULT_CONNECTION_LIMIT).unwrap();
        Ok(Self {
            connections: connections::Limits {
                workers: policy
                    .workers
                    .unwrap_or_else(|| parallelism.checked_mul(window).unwrap_or(NonZeroU32::MAX)),
                accepts_per_second: policy.accepts_per_second.unwrap_or(window),
            },
            logins_per_second: policy.logins_per_second.unwrap_or(window),
            messages_per_second: policy
                .messages_per_second
                .unwrap_or(NonZeroU32::new(32).unwrap()),
            inbound_bytes_per_second: policy
                .inbound_bytes_per_second
                .unwrap_or(NonZeroU32::new(256 * 1024).unwrap()),
            actor_queue: policy.actor_queue.unwrap_or(NonZeroU32::new(32).unwrap()),
            selection_workers: policy.selection_workers.unwrap_or(parallelism),
            outbound_queue: policy.outbound_queue.unwrap_or(NonZeroU32::new(8).unwrap()),
        })
    }
}

impl<'de> Deserialize<'de> for RuntimeLimits {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::resolve(RuntimePolicy::deserialize_object(d)?).map_err(de::Error::custom)
    }
}

impl Default for RuntimeLimits {
    fn default() -> Self {
        Self::resolve(RuntimePolicy::default()).expect("automatic runtime limits are valid")
    }
}
