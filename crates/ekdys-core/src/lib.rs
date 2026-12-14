//! Platform-neutral, in-memory authorization and plugin lifecycle management.
//! No transport, persistence, identity verification, or OS sandbox is provided.
pub mod encoding;
pub mod events;

/// Canonical three-component release versions with bounded decimal components.
pub fn version_parts(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.');
    let mut parsed = [0; 3];
    for part in &mut parsed {
        let text = parts.next()?;
        if text.is_empty()
            || text.len() > 5
            || (text.len() > 1 && text.starts_with('0'))
            || !text.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        *part = text.parse().ok()?;
    }
    parts.next().is_none().then_some(parsed)
}

/// Shared namespace and record syntax; validity does not grant data access.
pub fn valid_record_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.:-".contains(&byte)
        })
}

/// Byte ceiling for a declared plugin input and its UTF-8 event value.
pub const MAX_PLUGIN_INPUT_BYTES: usize = 2048;
/// Upload one storage page, including its bounded request metadata.
pub const MAX_ATTACHMENT_INPUT_BYTES: usize = 13 * 1024;
pub const MAX_HTTPS_ARGUMENT_BYTES: usize = 2048;
/// UTF-8 byte ceiling shared by package admission and worker execution.
pub const MAX_PLUGIN_SOURCE_BYTES: usize = 1024 * 1024;
mod host;
mod json;
mod json_text;
mod manifest;

pub use host::{
    CallTicket, Consent, ConsentRequest, Host, HostError, HostIdentity, PluginState, PluginStatus,
};
pub use json::{
    JsonError, JsonObject, MAX_JSON_BYTES, MAX_JSON_DEPTH, deserialize_objects, parse_json,
    validate_json,
};
pub use json_text::{JsonText, JsonTextRef};
pub use manifest::{
    ApiExport, ApiField, ApiScope, Capability, Contribution, Dependency, MAX_CONTRIBUTIONS,
    MAX_DEPENDENCIES, MAX_MANIFEST_BYTES, MAX_PLUGIN_RESOURCE_BYTES, MAX_PLUGIN_RESOURCES,
    MAX_PLUGIN_RESOURCES_BYTES, MAX_PRESENTATION_LANGUAGES, Manifest, ManifestError,
    NavigationBadgeType, PLUGIN_API_REQUEST_PREFIX, PLUGIN_RESOURCES_FILE, Permission, PluginEntry,
    PluginProgram, PluginResource, Repository, plugin_resource_bytes, valid_display_text,
    valid_display_title, valid_plugin_id, valid_plugin_resource_name, valid_presentation_language,
};
