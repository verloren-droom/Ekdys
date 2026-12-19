//! Shared wire types for the server and the isolated settings preview.
use crate::engine::protocol::one;
use ekdys_core::{JsonObject, MAX_JSON_BYTES, parse_json, valid_locale_tag};
use serde::{Deserialize, de};
use zeroize::Zeroizing;

pub const MANAGEMENT_VALUE_BYTES: usize = 176;
pub(super) const MAX_RECORD_BYTES: usize = 32 * 1024;

/// Only the trusted management ingress may classify a command as a description.
/// A description cannot redirect the host to a directory or storage operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Describe,
    Action,
}

impl Command {
    pub fn parse(input: &str) -> Result<Self, &'static str> {
        const INVALID: &str = "management_plugin_command_invalid";
        if input.len() > MANAGEMENT_VALUE_BYTES {
            return Err(INVALID);
        }
        let value = parse_json(input).map_err(|_| INVALID)?;
        let fields = value.as_object().ok_or(INVALID)?;
        match value["operation"].as_str() {
            Some("describe")
                if fields.len() == 2 && value["locale"].as_str().is_some_and(valid_locale_tag) =>
            {
                Ok(Self::Describe)
            }
            None | Some("describe" | "") => Err(INVALID),
            Some(_) => Ok(Self::Action),
        }
    }
}

/// Consume the first worker response directly. In particular, a replacement
/// record in an otherwise valid response must never reach the write path.
pub fn description(raw: &str) -> Result<Zeroizing<String>, &'static str> {
    const INVALID: &str = "management_plugin_response_invalid";
    let envelope = parse_json(raw).map_err(|_| INVALID)?;
    let view = &envelope["description"];
    if envelope.as_object().is_none_or(|fields| fields.len() != 2)
        || envelope["dataVersion"] != 1
        || view.as_object().is_none_or(|fields| fields.len() != 4)
        || !view["title"].is_string()
        || !view["sections"].is_array()
        || !view["operations"].is_array()
        || !view["labels"].is_object()
    {
        return Err(INVALID);
    }
    let output = Zeroizing::new(view.to_string());
    if output.len() > super::MAX_DATA_BYTES {
        return Err(INVALID);
    }
    Ok(output)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct DirectorySelection {
    #[serde(rename = "dataVersion", deserialize_with = "one")]
    _version: u8,
    operation: Directory,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Directory {
    Accounts,
    Keys {
        prefix: String,
        after: Option<String>,
    },
}

impl Directory {
    pub fn parse(raw: &str) -> Option<Self> {
        let JsonObject(selection): JsonObject<DirectorySelection> =
            serde_json::from_str(raw).ok()?;
        Some(selection.operation)
    }
}

pub struct TransformSelection {
    pub record: String,
    pub guards: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransformOutput {
    #[serde(rename = "dataVersion", deserialize_with = "one")]
    _data_version: u8,
    #[serde(deserialize_with = "replacement")]
    pub value: Option<Zeroizing<String>>,
    #[serde(
        deserialize_with = "super::action::bounded::<_, { ekdys_core::MAX_ATTACHMENT_INPUT_BYTES }>"
    )]
    pub response: Zeroizing<String>,
}

fn replacement<'de, D: de::Deserializer<'de>>(d: D) -> Result<Option<Zeroizing<String>>, D::Error> {
    #[derive(Deserialize)]
    struct Text(
        #[serde(deserialize_with = "super::action::bounded::<_, MAX_RECORD_BYTES>")]
        Zeroizing<String>,
    );
    Option::<Text>::deserialize(d).map(|text| text.map(|Text(text)| text))
}

impl TransformOutput {
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        if raw.len() > MAX_JSON_BYTES {
            return Err("invalid_storage_action");
        }
        let JsonObject(output) = serde_json::from_str(raw).map_err(|_| "invalid_storage_action")?;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_valid_localized_description_selects_the_read_only_path() {
        assert_eq!(
            Command::parse(r#"{"operation":"describe","locale":"zh-Hant-TW"}"#),
            Ok(Command::Describe)
        );
        assert_eq!(
            Command::parse(r#"{"operation":"list"}"#),
            Ok(Command::Action)
        );
        for bad in [
            r#"{"operation":"describe"}"#,
            r#"{"operation":"describe","locale":"en_us"}"#,
            r#"{"operation":"describe","locale":"en","value":"x"}"#,
            r#"{"operation":"describe","operation":"list","locale":"en"}"#,
        ] {
            assert_eq!(
                Command::parse(bad),
                Err("management_plugin_command_invalid")
            );
        }
    }

    #[test]
    fn description_rejects_storage_selection_writes_and_excess_data() {
        let page = json!({"title":"Test","sections":[],"operations":[],"labels":{}});
        let valid = json!({"dataVersion":1,"description":page});
        assert_eq!(*description(&valid.to_string()).unwrap(), page.to_string());
        for invalid in [
            json!({"dataVersion":1,"operation":"transform","record":"example:a"}),
            json!({"dataVersion":1,"operation":"accounts"}),
            json!({"dataVersion":1,"description":page,"value":"write"}),
            json!({"dataVersion":1,"description":{"title":"Test"}}),
            json!({"dataVersion":1,"description":{"title":"x".repeat(2048),"sections":[],"operations":[],"labels":{}}}),
        ] {
            assert!(description(&invalid.to_string()).is_err());
        }
    }
}
