//! Startup identities shared by the transport and Engine.
use std::collections::HashSet;

/// A transport slot is a one-based byte. Never narrow an unchecked index.
pub fn valid_subjects<'a>(subjects: impl IntoIterator<Item = &'a str>) -> bool {
    let mut ids = HashSet::new();
    for id in subjects {
        if !valid_subject_id(id) || !ids.insert(id) || u8::try_from(ids.len()).is_err() {
            return false;
        }
    }
    !ids.is_empty()
}

/// Stable ordinary-account identity for the existing Engine subject namespace.
/// Trusted assembly selects these at startup; no array position becomes identity.
pub fn account_subject(user: &str) -> Result<String, &'static str> {
    let suffix = user.strip_prefix("user:").ok_or("invalid_subject")?;
    ekdys_core::encoding::parse_hex::<16>(suffix).ok_or("invalid_subject")?;
    Ok(format!("subject:{suffix}"))
}
pub fn valid_subject_id(value: &str) -> bool {
    value.strip_prefix("subject:").is_some_and(|suffix| {
        value.len() <= 64
            && suffix
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && suffix.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-".contains(&byte)
            })
    })
}
