//! Shared wire types for the server and the isolated settings preview.
use crate::engine::protocol::one;
use ekdys_core::{JsonObject, MAX_JSON_BYTES};
use serde::{Deserialize, de};
use zeroize::Zeroizing;

pub const MANAGEMENT_VALUE_BYTES: usize = 176;
pub(super) const MAX_RECORD_BYTES: usize = 32 * 1024;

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
    #[serde(deserialize_with = "super::action::bounded::<_, { ekdys_core::MAX_ATTACHMENT_INPUT_BYTES }>")]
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
