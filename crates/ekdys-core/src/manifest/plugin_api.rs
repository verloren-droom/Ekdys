//! Exact same-host plugin API addresses and bounded read projections.

use super::{contributions, valid_plugin_id};
use serde::{Deserialize, Serialize, de};
use serde_json::Value;

pub const PLUGIN_API_REQUEST_PREFIX: &str = "api ";

#[derive(Clone, Copy)]
pub struct ApiScope<'a> {
    pub provider: &'a str,
    pub api: &'a str,
    pub operation: &'a str,
}

impl<'a> ApiScope<'a> {
    pub fn parse(value: &'a str) -> Option<Self> {
        let mut parts = value.strip_prefix("api:")?.split('/');
        let (provider, api, version, operation) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        (parts.next().is_none()
            && valid_plugin_id(provider)
            && contributions::identifier(api)
            && version == "1"
            && contributions::identifier(operation))
        .then_some(Self {
            provider,
            api,
            operation,
        })
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApiField {
    pub name: String,
    #[serde(deserialize_with = "field_limit")]
    pub max_bytes: u16,
}

fn field_limit<'de, D: de::Deserializer<'de>>(source: D) -> Result<u16, D::Error> {
    let bytes = f64::deserialize(source)?;
    if bytes.fract() != 0.0 || !(1.0..=128.0).contains(&bytes) {
        return Err(de::Error::custom("invalid plugin API field limit"));
    }
    Ok(bytes as u16)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApiExport {
    pub api: String,
    #[serde(deserialize_with = "super::version_one")]
    pub version: u8,
    pub operation: String,
    #[serde(deserialize_with = "crate::deserialize_objects")]
    pub input: Vec<ApiField>,
    #[serde(deserialize_with = "crate::deserialize_objects")]
    pub output: Vec<ApiField>,
}

impl ApiExport {
    pub(super) fn valid(&self) -> bool {
        contributions::identifier(&self.api)
            && contributions::identifier(&self.operation)
            && self.version == 1
            && fields_valid(&self.input)
            && fields_valid(&self.output)
    }

    pub fn validate_input(&self, value: &Value) -> bool {
        matches_shape(&self.input, value)
    }

    pub fn validate_output(&self, value: &Value) -> bool {
        matches_shape(&self.output, value)
    }
}

fn fields_valid(fields: &[ApiField]) -> bool {
    (1..=8).contains(&fields.len())
        && fields.iter().enumerate().all(|(index, field)| {
            contributions::identifier(&field.name)
                && (1..=128).contains(&field.max_bytes)
                && !fields[..index].iter().any(|other| other.name == field.name)
        })
}

fn matches_shape(fields: &[ApiField], value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == fields.len()
            && fields.iter().all(|field| {
                object
                    .get(&field.name)
                    .and_then(Value::as_str)
                    .is_some_and(|text| {
                        contributions::valid_display_text(text, usize::from(field.max_bytes))
                    })
            })
    })
}
