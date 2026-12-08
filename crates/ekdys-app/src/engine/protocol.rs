//! Strict event envelopes and declarative view validation shared by the engine paths.

use crate::limits::MAX_VIEW_BYTES;
use serde::{Deserialize, de};
use serde_json::Value;
use std::collections::HashSet;

use super::MAX_INTEGER;

/// One bounded, strict parse without admission, authority or request-ID effects.
/// Parse errors stay opaque until Engine applies its original control/subject
/// checks, so actor classification cannot change rejection priority.
pub struct ParsedRequest {
    parsed: Result<Value, &'static str>,
}

impl ParsedRequest {
    pub(super) fn is_input(&self) -> bool {
        self.parsed
            .as_ref()
            .is_ok_and(|value| value["kind"] == "input")
    }
    pub fn parse(raw: &str) -> Self {
        let parsed = if raw.len() > 16_384 {
            Err("invalid_input")
        } else {
            ekdys_core::parse_json(raw)
                .map_err(|_| "invalid_input")
                .and_then(|value| {
                    if value.is_object() {
                        Ok(value)
                    } else {
                        Err("invalid_input")
                    }
                })
        };
        Self { parsed }
    }

    pub fn is_data(&self) -> bool {
        self.parsed
            .as_ref()
            .is_ok_and(|value| value["kind"] == "data")
    }

    pub fn is_publication(&self) -> bool {
        self.parsed
            .as_ref()
            .is_ok_and(|value| value["kind"] == "event")
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub(super) fn is_upload(&self) -> bool {
        self.parsed
            .as_ref()
            .is_ok_and(|value| value["kind"] == "upload")
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub fn may_prepare_selection(
        &self,
        engine: &super::Engine,
        subject: &str,
        connection: u64,
    ) -> bool {
        self.is_data()
            || self.is_publication()
            || self.is_upload()
                && self.parsed.as_ref().is_ok_and(|value| {
                    value["operation"] == "begin"
                        || engine.is_final_append(subject, connection, value)
                })
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub(super) fn validate(&self) -> Result<(), &'static str> {
        self.parsed.as_ref().map(|_| ()).map_err(|error| *error)
    }

    pub(super) fn into_value(self) -> Result<Value, &'static str> {
        self.parsed
    }
}

pub(super) fn one<'de, D: de::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    if f64::deserialize(d)? == 1.0 {
        Ok(1)
    } else {
        Err(de::Error::custom("unsupported version"))
    }
}

#[cfg(all(feature = "sqlcipher", unix))]
pub(super) fn record_revision(text: &str) -> Option<u64> {
    if text.is_empty()
        || text.len() > 19
        || text.starts_with('0')
        || !text.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    text.parse().ok().filter(|value| *value <= i64::MAX as u64)
}

pub(super) fn safe_integer<'de, D: de::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let value = f64::deserialize(d)?;
    if (1.0..=MAX_INTEGER as f64).contains(&value) && value.fract() == 0.0 {
        Ok(value as u64)
    } else {
        Err(de::Error::custom("invalid integer"))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Input {
    #[serde(deserialize_with = "one")]
    pub(super) version: u8,
    pub(super) kind: String,
    #[serde(deserialize_with = "safe_integer")]
    pub(super) id: u64,
    #[serde(deserialize_with = "safe_integer")]
    pub(super) revision: u64,
    #[serde(deserialize_with = "safe_integer")]
    pub(super) input_revision: u64,
    pub(super) action: String,
    pub(super) value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AppOutput {
    #[serde(deserialize_with = "one")]
    pub(super) event_version: u8,
    pub(super) state: Value,
    pub(super) view: Value,
    #[serde(deserialize_with = "ekdys_core::deserialize_objects")]
    pub(super) events: Vec<Emission>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Emission {
    pub(super) topic: String,
    pub(super) payload: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Invocation {
    pub(super) action: String,
    pub(super) value: String,
}

pub(super) fn fields<'a>(
    value: &'a Value,
    expected: &[&str],
) -> Result<&'a serde_json::Map<String, Value>, &'static str> {
    let object = value.as_object().ok_or("invalid_view")?;
    if object.len() != expected.len() || expected.iter().any(|key| !object.contains_key(*key)) {
        return Err("invalid_view");
    }
    Ok(object)
}

pub(super) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

pub(super) fn text(value: &str, maximum: usize, nonblank: bool) -> bool {
    value.len() <= maximum
        && !value.chars().any(char::is_control)
        && (!nonblank
            || !value
                .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                .is_empty())
}

/// Normalize validated numeric fields before measuring or committing the view,
/// matching JavaScript's serialization of integer-valued numbers.
pub(super) fn validate_and_normalize_view(value: &mut Value) -> Result<(), &'static str> {
    let view = fields(value, &["inputBinding", "text", "input", "items"])?;
    if !matches!(view["inputBinding"].as_str(), Some("view" | "declaration"))
        || !view["text"].as_str().is_some_and(|s| text(s, 256, false))
    {
        return Err("invalid_view");
    }
    if !view["input"].is_null() {
        let input = if view["input"].get("attachmentPages").is_some() {
            let input = fields(
                &view["input"],
                &["id", "label", "maxBytes", "attachmentPages"],
            )?;
            if !input["attachmentPages"].is_boolean() {
                return Err("invalid_view");
            }
            input
        } else {
            fields(&view["input"], &["id", "label", "maxBytes"])?
        };
        let maximum = input["maxBytes"].as_f64().ok_or("invalid_view")?;
        if !input["id"].as_str().is_some_and(identifier)
            || !input["label"].as_str().is_some_and(|s| text(s, 128, true))
            || maximum.fract() != 0.0
            || !(1.0..=ekdys_core::MAX_PLUGIN_INPUT_BYTES as f64).contains(&maximum)
        {
            return Err("invalid_view");
        }
    }
    let items = view["items"].as_array().ok_or("invalid_view")?;
    if items.len() > 16 {
        return Err("invalid_view");
    }
    let mut seen = HashSet::new();
    for item in items {
        let item = fields(item, &["id", "text"])?;
        let id = item["id"].as_str().ok_or("invalid_view")?;
        if !identifier(id)
            || !seen.insert(id)
            || !item["text"].as_str().is_some_and(|s| text(s, 768, false))
        {
            return Err("invalid_view");
        }
    }
    if !value["input"].is_null() {
        let maximum = value["input"]["maxBytes"].as_f64().unwrap() as u64;
        value["input"]["maxBytes"] = Value::from(maximum);
    }
    if !super::fits_json_budget(value, MAX_VIEW_BYTES) {
        return Err("invalid_view");
    }
    Ok(())
}
