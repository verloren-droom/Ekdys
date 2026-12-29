//! One device action, bound to the owning widget and its execution mode.
use super::*;
use crate::host::widget::WidgetActionTicket;
use ekdys_core::CallTicket;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    request: String,
    result: Value,
}

pub(super) struct Pending {
    request: String,
    revision: u64,
    id: String,
    capability: Capability,
    permit: CallTicket,
    action: WidgetActionTicket,
    pub(super) deadline: Instant,
    system_allowed: bool,
    pub(super) background: bool,
}

impl Runtime<'_> {
    pub(super) fn start_device(
        &mut self,
        revision: u64,
        id: &str,
        capability: Capability,
        action: WidgetActionTicket,
        text: Option<String>,
        background: bool,
    ) -> Result<Value, CallError> {
        let plugin = &self.package.manifest().name;
        let Ok(permit) = self.host.begin_call(plugin, capability) else {
            return Ok(self.action_rejected(revision, "device_permission_denied"));
        };
        let text_limit = if capability == Capability::HttpsRequest {
            ekdys_core::MAX_HTTPS_ARGUMENT_BYTES
        } else {
            512
        };
        if text.as_ref().is_some_and(|s| s.len() > text_limit) {
            return Ok(self.action_rejected(revision, "device_text_too_large"));
        }
        let now = Instant::now();
        let deadline = self.deadline.min(now + Duration::from_secs(45));
        let mut bytes = [0; 16];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| "device_request_unavailable")?;
        let request = ekdys_core::encoding::encode_hex(&bytes);
        let mut response = json!({"status":"device_request","widgetId":self.id,"revision":revision,
            "request":request,"capability":capability,"timeoutMs":(deadline - now).as_millis() as u64});
        if capability == Capability::HttpsRequest {
            response["package"] = ekdys_core::encoding::encode_hex(self.package.sha256()).into();
        }
        if let Some(text) = text {
            response["text"] = text.into();
        }
        self.pending_device = Some(Pending {
            request,
            revision,
            id: id.into(),
            capability,
            permit,
            action,
            deadline,
            system_allowed: false,
            background,
        });
        Ok(response)
    }
}

impl Reply {
    pub(super) fn system_allowed(&self) -> bool {
        self.result
            .as_object()
            .is_some_and(|fields| fields.len() == 1 && self.result["status"] == "authorized")
    }
}

impl Pending {
    fn check(
        &self,
        runtime: &Runtime<'_>,
        revision: u64,
        id: &str,
        reply: &Reply,
    ) -> Result<(), &'static str> {
        if reply.request != self.request || revision != self.revision || id != self.id {
            return Err("device_request_stale");
        }
        if Instant::now() >= self.deadline {
            return Err("device_request_expired");
        }
        runtime
            .host
            .validate_call(
                &runtime.package.manifest().name,
                &self.permit,
                self.capability,
            )
            .map_err(|_| "device_permission_denied")
    }

    pub(super) fn allow(
        mut self,
        runtime: &mut Runtime<'_>,
        revision: u64,
        id: &str,
        reply: &Reply,
    ) -> Result<Value, &'static str> {
        self.check(runtime, revision, id, reply)?;
        if self.system_allowed {
            return Err("device_request_stale");
        }
        self.system_allowed = true;
        let response = json!({"status":"device_ready","widgetId":runtime.id,"revision":revision,
            "request":self.request,"timeoutMs":self.deadline.saturating_duration_since(Instant::now()).as_millis() as u64});
        runtime.pending_device = Some(self);
        Ok(response)
    }

    pub(super) fn accepts_large_result(&self) -> bool {
        self.system_allowed
            && matches!(
                self.capability,
                Capability::CameraCapture | Capability::MicrophoneRecord | Capability::HttpsRequest
            )
    }

    pub(super) fn complete(
        mut self,
        runtime: &Runtime<'_>,
        revision: u64,
        id: &str,
        reply: Reply,
    ) -> Result<WidgetActionTicket, &'static str> {
        self.check(runtime, revision, id, &reply)?;
        if !self.system_allowed && matches!(reply.result["status"].as_str(), Some("ok" | "unknown"))
        {
            return Err("device_result_invalid");
        }
        if !valid_result(self.capability, &reply.result) {
            return Err("device_result_invalid");
        }
        self.action.device_result = Some(reply.result);
        Ok(self.action)
    }
}

fn valid_result(capability: Capability, value: &Value) -> bool {
    let Some(fields) = value.as_object() else {
        return false;
    };
    match fields.get("status").and_then(Value::as_str) {
        Some("failed") if capability == Capability::HttpsRequest && fields.len() == 2 => {
            value["code"].as_str().is_some_and(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            })
        }
        Some("denied" | "cancelled" | "unavailable" | "timeout" | "failed") => fields.len() == 1,
        Some("unknown") => {
            matches!(
                capability,
                Capability::ClipboardWrite
                    | Capability::NotificationShow
                    | Capability::HttpsRequest
            ) && fields.len() == 1
        }
        Some("ok") => match capability {
            Capability::HttpsRequest => {
                fields.len() == 1
                    || (fields.len() == 2
                        && value["text"].as_str().is_some_and(|s| {
                            !s.trim().is_empty()
                                && s.len() <= 4096
                                && !s
                                    .chars()
                                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
                        }))
            }
            Capability::FileRead => {
                fields.len() == 2
                    && value["text"].as_str().is_some_and(|text| {
                        !text.is_empty()
                            && text.len() <= 1024
                            && !text
                                .chars()
                                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
                    })
            }
            Capability::ClipboardRead => {
                fields.len() == 2
                    && fields.get("text").is_some_and(|text| {
                        text.is_null() || text.as_str().is_some_and(|s| s.len() <= 512)
                    })
            }
            Capability::ClipboardWrite | Capability::NotificationShow => fields.len() == 1,
            Capability::CameraCapture => {
                fields.len() == 2
                    && value["jpeg"].as_str().is_some_and(|data| {
                        data.len() <= 10_924
                            && data_encoding::BASE64
                                .decode(data.as_bytes())
                                .is_ok_and(|bytes| {
                                    bytes.len() <= 8192
                                        && bytes.starts_with(&[0xff, 0xd8, 0xff])
                                        && bytes.ends_with(&[0xff, 0xd9])
                                })
                    })
            }
            Capability::MicrophoneRecord => {
                fields.len() == 2
                    && value["pcm"].as_str().is_some_and(|data| {
                        data.len() == 10668
                            && data_encoding::BASE64
                                .decode(data.as_bytes())
                                .is_ok_and(|bytes| bytes.len() == 8000)
                    })
            }
            Capability::BluetoothScan => fields.len() == 2 && value["nearby"].is_boolean(),
            Capability::NfcRead => {
                fields.len() == 2
                    && value["text"].as_str().is_some_and(|s| {
                        !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
                    })
            }
            Capability::HapticsPulse => fields.len() == 1,
            Capability::LocationApproximate => {
                fields.len() == 3
                    && value["latitudeTenths"]
                        .as_i64()
                        .is_some_and(|n| (-900..=900).contains(&n))
                    && value["longitudeTenths"]
                        .as_i64()
                        .is_some_and(|n| (-1800..=1800).contains(&n))
            }
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ekdys_core::parse_json;

    const OP: Capability = Capability::LocationApproximate;

    fn projection() -> Value {
        json!({"widgetVersion":1,"state":null,"view":{"text":"","actions":[
            {"id":"locate","label":"Locate","device":OP}]}})
    }

    fn mounted(selected: &[Capability]) -> Runtime<'static> {
        let manifest = json!({"formatVersion":1,"apiVersion":1,"name":"dev.example.device",
            "version":"0.1.1","target":"client","main":"plugin.js",
            "contributions":[{"type":"ui.navigation","label":"Test"}],
            "permissions":[
                {"capability":OP,"required":false,"scope":"self","purpose":"Synthetic test"}]});
        let package = Package::from_parts(&manifest.to_string(), "void 0".into()).unwrap();
        let mut runtime = Runtime::new(package, Path::new("unused"), 1, false).unwrap();
        runtime
            .grant(selected, Instant::now() + WIDGET_LIFETIME)
            .unwrap();
        runtime
            .mount_with(|_, _| Ok(projection().to_string()))
            .unwrap();
        runtime
    }

    fn locate(revision: u64, device: Option<Reply>) -> WidgetAction {
        WidgetAction {
            widget_id: 1,
            revision,
            action: "locate".into(),
            value: None,
            quote: None,
            device,
            background: false,
        }
    }

    fn begin(runtime: &mut Runtime<'_>, revision: u64) -> Value {
        runtime
            .action_with(locate(revision, None), |_, _| panic!("early dispatch"))
            .unwrap()
    }

    fn complete(runtime: &mut Runtime<'_>, start: &Value, result: Value) -> Value {
        let reply = Reply {
            request: start["request"].as_str().unwrap().into(),
            result: result.clone(),
        };
        runtime
            .action_with(locate(1, Some(reply)), |_, input| {
                assert_eq!(parse_json(input).unwrap()["event"]["deviceResult"], result);
                Ok(projection().to_string())
            })
            .unwrap()
    }

    #[test]
    fn device_delivery_is_bound_to_the_current_optional_grant_and_original_request() {
        let mut denied = mounted(&[]);
        assert_eq!(begin(&mut denied, 1)["code"], "device_permission_denied");
        let mut runtime = mounted(&[OP]);
        let start = begin(&mut runtime, 1);
        let first = begin(&mut runtime, 1);
        assert_ne!(first["request"], start["request"]);
        let ok = json!({"status":"ok","latitudeTenths":42,"longitudeTenths":-27});
        assert_eq!(
            complete(&mut runtime, &start, ok.clone())["code"],
            "device_request_stale"
        );
        let start = begin(&mut runtime, 1);
        runtime.pending_device.as_mut().unwrap().deadline = Instant::now();
        assert_eq!(
            complete(&mut runtime, &start, ok.clone())["code"],
            "device_request_expired"
        );
        let start = begin(&mut runtime, 1);
        assert_eq!(
            complete(&mut runtime, &start, json!({"status":"ok","nearby":true}))["code"],
            "device_result_invalid"
        );
        assert_eq!(
            complete(&mut runtime, &start, ok.clone())["code"],
            "device_request_stale"
        );
        let start = begin(&mut runtime, 1);
        assert_eq!(
            complete(&mut runtime, &start, ok.clone())["code"],
            "device_result_invalid"
        );
        let start = begin(&mut runtime, 1);
        let approval = Reply {
            request: start["request"].as_str().unwrap().into(),
            result: json!({"status":"authorized"}),
        };
        let ready = runtime
            .action_with(locate(1, Some(approval)), |_, _| {
                panic!("hardware has not run")
            })
            .unwrap();
        assert_eq!(ready["status"], "device_ready");
        assert_eq!(complete(&mut runtime, &start, ok.clone())["revision"], 2);
        let mut runtime = mounted(&[OP]);
        let start = begin(&mut runtime, 1);
        runtime
            .host
            .decide("dev.example.device", OP, Consent::Deny, Duration::ZERO)
            .unwrap();
        let reply = Reply {
            request: start["request"].as_str().unwrap().into(),
            result: ok,
        };
        let revoked = runtime.action_with(locate(1, Some(reply)), |_, _| panic!("revoked"));
        assert!(revoked.is_err());
        assert_eq!(runtime.widget.as_ref().unwrap().revision(), 1);
    }

    #[test]
    fn each_sensor_discloses_only_its_bounded_output() {
        for (operation, result) in [
            (
                Capability::BluetoothScan,
                json!({"status":"ok","nearby":false}),
            ),
            (
                Capability::NfcRead,
                json!({"status":"ok","text":"字".repeat(85)}),
            ),
            (
                Capability::FileRead,
                json!({"status":"ok","text":format!("{}\r\n\t!", "字".repeat(340))}),
            ),
            (Capability::HapticsPulse, json!({"status":"ok"})),
            (
                OP,
                json!({"status":"ok","latitudeTenths":-900,"longitudeTenths":1800}),
            ),
        ] {
            assert!(valid_result(operation, &result));
            for status in ["denied", "cancelled", "unavailable", "timeout", "failed"] {
                assert!(valid_result(operation, &json!({"status":status})));
                assert!(!valid_result(
                    operation,
                    &json!({"status":status,"text":"private"})
                ));
            }
            let mut extra = result;
            extra["identifier"] = "unexpected".into();
            assert!(!valid_result(operation, &extra));
        }
        assert!(!valid_result(
            OP,
            &json!({"status":"ok","latitudeTenths":901,"longitudeTenths":0})
        ));
        for text in ["", "a\0b", "a\u{85}b", &"字".repeat(342)] {
            assert!(!valid_result(
                Capability::FileRead,
                &json!({"status":"ok","text":text})
            ));
        }
        assert!(!valid_result(
            Capability::NfcRead,
            &json!({"status":"ok","text":"字".repeat(86)})
        ));
    }
}
