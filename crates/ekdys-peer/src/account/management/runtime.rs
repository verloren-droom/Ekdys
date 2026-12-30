//! Deployment overrides. The server resolves omitted values from its own resources.
use ekdys_core::JsonObject;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::num::NonZeroU32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimePolicy {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "positive")]
    pub workers: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "positive")]
    pub accepts_per_second: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "positive")]
    pub logins_per_second: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "positive")]
    pub messages_per_second: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "positive")]
    pub inbound_bytes_per_second: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "positive")]
    pub actor_queue: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "outbound")]
    pub outbound_queue: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "positive")]
    pub selection_workers: Option<NonZeroU32>,
}

impl RuntimePolicy {
    /// A response and its change notification are reserved together.
    pub const MIN_OUTBOUND_QUEUE: u32 = 2;

    pub fn validate(&self) -> Result<(), &'static str> {
        check_outbound(self.outbound_queue).map(|_| ())
    }

    pub fn deserialize_object<'de, D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        JsonObject::<Self>::deserialize(d).map(|object| object.0)
    }
}

// Explicit null must not silently clear a limit. Only omission selects automatic sizing.
fn positive<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NonZeroU32>, D::Error> {
    NonZeroU32::deserialize(d).map(Some)
}

fn outbound<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NonZeroU32>, D::Error> {
    check_outbound(positive(d)?).map_err(de::Error::custom)
}

fn check_outbound(value: Option<NonZeroU32>) -> Result<Option<NonZeroU32>, &'static str> {
    if value.is_some_and(|n| n.get() < RuntimePolicy::MIN_OUTBOUND_QUEUE) {
        return Err("runtime_policy_invalid");
    }
    Ok(value)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
pub enum RuntimePolicyAction {
    Read {},
    Set {
        scope: String,
        revision: u32,
        #[serde(deserialize_with = "RuntimePolicy::deserialize_object")]
        limits: RuntimePolicy,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::management::{Action, Request};
    use serde_json::{Value, json};

    #[test]
    fn runtime_policy_round_trips_only_explicit_limits_and_requires_confirmation_for_writes() {
        let scope = "a".repeat(64);
        let read = json!({"runtime-policy": {"operation": "read"}});
        let explicit = json!({
            "workers": 1, "acceptsPerSecond": 2, "loginsPerSecond": 3,
            "messagesPerSecond": 4, "inboundBytesPerSecond": u32::MAX,
            "actorQueue": 6, "outboundQueue": RuntimePolicy::MIN_OUTBOUND_QUEUE, "selectionWorkers": 8
        });
        for document in [
            read,
            json!({"runtime-policy": {"operation":"set", "scope":scope, "revision":1, "limits":explicit}}),
            json!({"runtime-policy": {"operation":"set", "scope":scope, "revision":2, "limits":{}}}),
            json!({"runtime-policy": {"operation":"set", "scope":scope, "revision":3, "limits":{"workers": 1}}}),
        ] {
            let action: Action = serde_json::from_value(document.clone()).unwrap();
            assert_eq!(
                action.changes_state(),
                document["runtime-policy"]["operation"] == "set"
            );
            assert_eq!(action.name(), "runtime-policy");
            assert_eq!(action.command(), None);
            let request = Request::new(action).unwrap();
            let decoded = Request::parse(&request.bytes().unwrap()).unwrap();
            assert_eq!(serde_json::to_value(decoded.action).unwrap(), document);
        }
    }

    #[test]
    fn runtime_policy_rejects_malformed_overrides_instead_of_resetting_them() {
        let scope = "a".repeat(64);
        for limits in [
            Value::Null,
            json!([]),
            json!({"workers": null}),
            json!({"workers": 0}),
            json!({"workers": -1}),
            json!({"workers": u64::from(u32::MAX) + 1}),
            json!({"outboundQueue": 1}),
            json!({"selectionWorkers": 1.5}),
            json!({"actorQueue": "4"}),
            json!({"accepts_per_second": 4}),
        ] {
            let value = json!({"operation":"set","scope":scope,"revision":0,"limits":limits});
            assert!(serde_json::from_value::<RuntimePolicyAction>(value).is_err());
        }
        for invalid in [
            r#"{"operation":"read","limits":{}}"#,
            r#"{"operation":"set","revision":0,"limits":{}}"#,
            r#"{"operation":"set","scope":"a","revision":0}"#,
            r#"{"operation":"set","scope":"a","limits":{}}"#,
            r#"{"operation":"set","scope":"a","revision":0,"limits":{"workers":1,"workers":2}}"#,
        ] {
            assert!(serde_json::from_str::<RuntimePolicyAction>(invalid).is_err());
        }
        let unbound = Action::RuntimePolicy(RuntimePolicyAction::Set {
            scope: "invalid".into(),
            revision: 0,
            limits: RuntimePolicy::default(),
        });
        assert_eq!(Request::new(unbound).err(), Some("runtime_policy_invalid"));
        let limits = RuntimePolicy {
            outbound_queue: Some(NonZeroU32::MIN),
            ..Default::default()
        };
        let write = Action::RuntimePolicy(RuntimePolicyAction::Set {
            scope,
            revision: 0,
            limits,
        });
        assert_eq!(Request::new(write).err(), Some("runtime_policy_invalid"));
    }
}
