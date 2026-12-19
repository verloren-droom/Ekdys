//! Public deployment policy. Protocol sizes and authentication deadlines stay fixed.
use crate::connections;
use serde::{Deserialize, Deserializer, de};
use std::num::NonZeroU32;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeLimits {
    pub(super) connections: connections::Limits,
    pub(super) logins_per_second: NonZeroU32,
    pub(super) messages_per_second: NonZeroU32,
    pub(super) inbound_bytes_per_second: NonZeroU32,
    pub actor_queue: NonZeroU32,
    #[serde(deserialize_with = "outbound_queue")]
    pub(super) outbound_queue: NonZeroU32,
}

// A delivery reserves the response and the associated change notification.
fn outbound_queue<'de, D: Deserializer<'de>>(d: D) -> Result<NonZeroU32, D::Error> {
    let size = NonZeroU32::deserialize(d)?;
    if size.get() < 2 {
        return Err(de::Error::custom("outboundQueue requires two slots"));
    }
    Ok(size)
}

impl Default for RuntimeLimits {
    fn default() -> Self {
        Self {
            connections: connections::Limits::default(),
            logins_per_second: NonZeroU32::new(8).unwrap(),
            messages_per_second: NonZeroU32::new(32).unwrap(),
            inbound_bytes_per_second: NonZeroU32::new(256 * 1024).unwrap(),
            actor_queue: NonZeroU32::new(32).unwrap(),
            outbound_queue: NonZeroU32::new(8).unwrap(),
        }
    }
}
