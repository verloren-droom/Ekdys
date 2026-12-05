//! Shared strict text encodings for public authentication metadata.

pub(crate) use ekdys_core::encoding::{encode_hex, parse_hex};
use serde::Serialize;

/// Public signing output; neither the seed nor the private key is serialized.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureProof {
    pub public_key: String,
    pub signature: String,
}

pub(crate) fn valid_identity_id(value: &str, prefix: &str) -> bool {
    let Some(suffix) = value.strip_prefix(prefix) else {
        return false;
    };
    value.len() <= 64
        && suffix
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && suffix
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-".contains(&byte))
}
