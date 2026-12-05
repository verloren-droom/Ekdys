//! CLI-owned, one-use clipboard requests. Native adapters execute; Host authorizes.
//! No plugin identity, approval or native method name is accepted from the wire.
use ekdys_core::{CallTicket, Capability, Host, JsonObject, JsonText, MAX_JSON_BYTES};
use ekdys_executor::CancellationSignal;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

#[cfg(target_os = "macos")]
pub mod macos;

pub const MAX_CLIPBOARD_TEXT_BYTES: usize = 8192;
pub const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(1);
mod consent;
pub use consent::{Access, ConsentDetails, Pending, PendingGroup, request_on_use};

/// The trusted entry's original budget; never reset during native dispatch.
pub struct Control<'a> {
    deadline: Instant,
    cancelled: &'a dyn CancellationSignal,
}
impl<'a> Control<'a> {
    pub fn new(parent_deadline: Instant, cancelled: &'a dyn CancellationSignal) -> Self {
        Self {
            deadline: parent_deadline.min(Instant::now() + CLIPBOARD_TIMEOUT),
            cancelled,
        }
    }
    pub fn check(&self) -> Result<(), &'static str> {
        if self.cancelled.is_cancelled() {
            Err("clipboard_cancelled")
        } else if Instant::now() >= self.deadline {
            Err("clipboard_deadline_exceeded")
        } else {
            Ok(())
        }
    }
    pub fn remaining(&self) -> Result<Duration, &'static str> {
        self.check()?;
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|duration| !duration.is_zero())
            .ok_or("clipboard_deadline_exceeded")
    }
    pub fn cancellation(&self) -> &dyn CancellationSignal {
        self.cancelled
    }
}

/// Trusted platform assembly only. Do not expose this trait/instance to plugins
/// or bind it directly to a WebView command. It carries no permission authority.
pub trait Backend {
    fn exchange(&mut self, request: &str, control: &Control<'_>) -> Result<String, &'static str>;
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    #[serde(deserialize_with = "version")]
    clipboard_version: u8,
    operation: String,
    #[serde(
        default,
        deserialize_with = "bytes",
        skip_serializing_if = "Option::is_none"
    )]
    max_bytes: Option<usize>,
    #[serde(
        default,
        deserialize_with = "text",
        serialize_with = "serialize_text",
        skip_serializing_if = "Option::is_none"
    )]
    text: Option<Zeroizing<String>>,
}
fn version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    if f64::deserialize(d)? == 1.0 {
        Ok(1)
    } else {
        Err(serde::de::Error::custom("version"))
    }
}
fn bytes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<usize>, D::Error> {
    let value = f64::deserialize(d)?;
    if (1.0..=MAX_CLIPBOARD_TEXT_BYTES as f64).contains(&value) && value.fract() == 0.0 {
        Ok(Some(value as usize))
    } else {
        Err(serde::de::Error::custom("size"))
    }
}
fn text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Zeroizing<String>>, D::Error> {
    String::deserialize(d).map(|text| Some(Zeroizing::new(text)))
}

fn serialize_text<S: serde::Serializer>(
    value: &Option<Zeroizing<String>>,
    s: S,
) -> Result<S::Ok, S::Error> {
    value.as_deref().map(String::as_str).serialize(s)
}

/// Owns the exact request and original ticket until its sole native dispatch.
/// Dropping it performs no clipboard access and releases all temporary text.
pub struct Prepared<'a> {
    plugin: String,
    ticket: CallTicket,
    capability: Capability,
    request: Request,
    control: Control<'a>,
}
impl<'a> Prepared<'a> {
    /// `plugin` MUST come from the trusted current execution context. The SDK
    /// request cannot select it. Grant/consent is a separate trusted Host action.
    pub fn new(
        host: &Host,
        plugin: &str,
        input: &str,
        control: &Control<'a>,
    ) -> Result<Self, &'static str> {
        control.check()?;
        let (request, capability) = Request::parse(input)?;
        let ticket = host
            .begin_call(plugin, capability)
            .map_err(|error| error.code())?;
        Ok(Self {
            plugin: plugin.into(),
            ticket,
            capability,
            request,
            control: Control {
                deadline: control.deadline,
                cancelled: control.cancelled,
            },
        })
    }

    /// Checks before access and delivery. An attempted write has unknown outcome
    /// on any later failure; never replay it or restore another app's clipboard.
    pub fn execute(
        self,
        host: &Host,
        backend: &mut impl Backend,
    ) -> Result<JsonText, &'static str> {
        let check = || {
            self.control.check()?;
            host.validate_call(&self.plugin, &self.ticket, self.capability)
                .map_err(|error| error.code())
        };
        check()?;
        let input = Zeroizing::new(
            serde_json::to_string(&self.request).map_err(|_| "clipboard_request_invalid")?,
        );
        check()?;
        let writing = self.capability == Capability::ClipboardWrite;
        let result = (|| {
            let response = JsonText::new(backend.exchange(&input, &self.control)?)
                .map_err(|_| "clipboard_response_invalid")?;
            check()?;
            validate_reply(&response, &self.request)?;
            check()?;
            // JsonText takes ownership of the validated response and clears it
            // on drop; no Value tree or second serialization of secret text.
            Ok(response)
        })();
        result.map_err(|error| {
            if writing {
                "clipboard_write_unknown"
            } else {
                error
            }
        })
    }
}

impl Request {
    fn parse(input: &str) -> Result<(Self, Capability), &'static str> {
        // This closed schema accepts only bounded scalars. Its typed visitor
        // rejects duplicate/unknown fields, nested values and invalid numbers;
        // no general JSON tree/duplicate-key prepass is needed before decoding.
        if input.len() > MAX_JSON_BYTES {
            return Err("clipboard_request_invalid");
        }
        let JsonObject(request): JsonObject<Request> =
            serde_json::from_str(input).map_err(|_| "clipboard_request_invalid")?;
        let capability = match (request.operation.as_str(), request.max_bytes, &request.text) {
            ("read", Some(1..=MAX_CLIPBOARD_TEXT_BYTES), None) => Capability::ClipboardRead,
            ("write", None, Some(text)) if text.len() <= MAX_CLIPBOARD_TEXT_BYTES => {
                Capability::ClipboardWrite
            }
            _ => return Err("clipboard_request_invalid"),
        };
        if request.clipboard_version != 1 {
            return Err("clipboard_request_invalid");
        }
        Ok((request, capability))
    }
}

fn validate_reply(response: &JsonText, request: &Request) -> Result<(), &'static str> {
    #[derive(Deserialize)]
    #[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
    enum Reply {
        Read {
            #[serde(rename = "clipboardVersion", deserialize_with = "version")]
            clipboard_version: u8,
            #[serde(deserialize_with = "optional_text")]
            text: Option<Zeroizing<String>>,
        },
        Write {
            #[serde(rename = "clipboardVersion", deserialize_with = "version")]
            clipboard_version: u8,
        },
        Error {
            #[serde(rename = "clipboardVersion", deserialize_with = "version")]
            clipboard_version: u8,
            code: String,
        },
    }
    fn optional_text<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Zeroizing<String>>, D::Error> {
        Option::<String>::deserialize(d).map(|text| text.map(Zeroizing::new))
    }
    let JsonObject(reply): JsonObject<Reply> =
        serde_json::from_str(response).map_err(|_| "clipboard_response_invalid")?;
    match reply {
        Reply::Read {
            clipboard_version: 1,
            text,
        } if request.operation == "read"
            && text
                .as_ref()
                .is_none_or(|text| text.len() <= request.max_bytes.unwrap()) =>
        {
            Ok(())
        }
        Reply::Write {
            clipboard_version: 1,
        } if request.operation == "write" => Ok(()),
        Reply::Error {
            clipboard_version: 1,
            code,
        } => Err(match code.as_str() {
            "clipboard_empty_type" => "clipboard_empty_type",
            "clipboard_too_large" => "clipboard_too_large",
            "clipboard_denied" => "clipboard_denied",
            "clipboard_unavailable" => "clipboard_unavailable",
            _ => "clipboard_response_invalid",
        }),
        _ => Err("clipboard_response_invalid"),
    }
}

#[cfg(test)]
mod tests;
