use super::CallError;
use ekdys_core::{Capability, Host, parse_json};
use serde_json::Value;
struct Action {
    capability: Capability,
    payload: Value,
}

impl Action {
    fn parse(text: &str) -> Result<Self, CallError> {
        let invalid = || CallError::from("invalid_action");
        let Value::Object(mut fields) = parse_json(text).map_err(|_| invalid())? else {
            return Err(invalid());
        };
        if fields.len() != 2 {
            return Err(invalid());
        }
        let capability = serde_json::from_value(fields.remove("capability").ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
        // The shared parser has checked the entire tree, including duplicate
        // keys, depth and numbers. Transfer the payload without rebuilding it.
        let payload = fields.remove("payload").ok_or_else(invalid)?;
        Ok(Self {
            capability,
            payload,
        })
    }
}

/// Execute a calculation and commit its bounded action through the host authority.
/// The evaluator receives no authority; its output is validated here independently.
pub fn execute_authorized(
    host: &Host,
    plugin_id: &str,
    requested: Capability,
    evaluate: impl FnOnce() -> Result<String, CallError>,
) -> Result<Value, CallError> {
    if !matches!(requested, Capability::Echo | Capability::Status) {
        return Err("unsupported_action".into());
    }
    let ticket = host
        .begin_call(plugin_id, requested)
        .map_err(|error| error.code())?;
    let output = evaluate()?;
    let action = Action::parse(&output)?;
    host.finish_call(plugin_id, ticket, action.capability)
        .map_err(|error| error.code())?;
    match action.capability {
        Capability::Echo => Ok(action.payload),
        Capability::Status => {
            let status = host.status(plugin_id).map_err(|error| error.code())?;
            Ok(serde_json::json!({"id": status.id, "state": status.state}))
        }
        Capability::AppHandle
        | Capability::EventSubscribe
        | Capability::EventRead
        | Capability::AppInvoke
        | Capability::RecordRead
        | Capability::RecordWrite
        | Capability::StorageRead
        | Capability::StorageWrite
        | Capability::MediaDecode
        | Capability::ClipboardRead
        | Capability::ClipboardWrite
        | Capability::PeerConnect
        | Capability::PeerListen
        | Capability::CameraCapture
        | Capability::MicrophoneRecord
        | Capability::BluetoothScan
        | Capability::NfcRead
        | Capability::HapticsPulse
        | Capability::LocationApproximate
        | Capability::HttpsRequest
        | Capability::NotificationShow
        | Capability::AccountInvoke => Err("unsupported_action".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_payload_transfer_keeps_exact_shape_and_bounded_json_validation() {
        for payload in [
            "null",
            "false",
            "7",
            r#""中文\u0000""#,
            r#"[1,{"nested":[true,null]}]"#,
        ] {
            let action = Action::parse(&format!(
                r#"{{"capability":"host.echo","payload":{payload}}}"#
            ))
            .unwrap();
            assert_eq!(action.capability, Capability::Echo);
            assert_eq!(action.payload, parse_json(payload).unwrap());
        }
        for text in [
            "null",
            r#"["host.echo",null]"#,
            r#"{"capability":"host.echo"}"#,
            r#"{"capability":"host.echo","unknown":null}"#,
            r#"{"capability":"host.echo","payload":null,"approved":true}"#,
            r#"{"capability":"host.echo","payload":null,"payload":7}"#,
            r#"{"capability":"host.echo","payload":{"x":1,"\u0078":2}}"#,
            r#"{"capability":"host.echo","payload":9007199254740992}"#,
            r#"{"capability":{"host.echo":null},"payload":null}"#,
            r#"{"capability":"unknown","payload":null}"#,
            r#"{"capability":"host.echo","payload":null} false"#,
        ] {
            assert_eq!(
                Action::parse(text).err(),
                Some("invalid_action".into()),
                "{text}"
            );
        }
        let envelope = |payload| format!(r#"{{"capability":"host.echo","payload":{payload}}}"#);
        let nested = |levels| format!("{}null{}", "[".repeat(levels), "]".repeat(levels));
        assert!(Action::parse(&envelope(nested(ekdys_core::MAX_JSON_DEPTH - 1))).is_ok());
        assert!(Action::parse(&envelope(nested(ekdys_core::MAX_JSON_DEPTH))).is_err());
        let overhead = envelope("\"\"".to_owned()).len();
        let exact = envelope(format!(
            "\"{}\"",
            "x".repeat(ekdys_core::MAX_JSON_BYTES - overhead)
        ));
        assert_eq!(exact.len(), ekdys_core::MAX_JSON_BYTES);
        assert!(Action::parse(&exact).is_ok());
        assert!(Action::parse(&(exact + " ")).is_err());
        assert!(Action::parse(&envelope("null".to_owned())).is_ok());
    }

    #[test]
    fn local_action_entry_rejects_unsupported_capabilities_before_evaluation() {
        let host = Host::new().unwrap();
        for capability in [
            Capability::AppHandle,
            Capability::EventSubscribe,
            Capability::EventRead,
            Capability::AppInvoke,
            Capability::RecordRead,
            Capability::RecordWrite,
            Capability::StorageRead,
            Capability::StorageWrite,
            Capability::ClipboardRead,
            Capability::ClipboardWrite,
            Capability::PeerConnect,
            Capability::PeerListen,
        ] {
            assert_eq!(
                execute_authorized(&host, "dev.test.event", capability, || panic!(
                    "unsupported evaluator must not run"
                )),
                Err("unsupported_action".into())
            );
        }
    }
}
