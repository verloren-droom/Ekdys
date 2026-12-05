//! Platform-neutral, in-memory authorization and plugin lifecycle management.
//! No transport, persistence, identity verification, or OS sandbox is provided.
pub mod encoding;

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
    ApiExport, ApiField, ApiScope, Capability, Contribution, Dependency, GithubSource,
    MAX_CONTRIBUTIONS, MAX_DEPENDENCIES, MAX_MANIFEST_BYTES, MAX_PLUGIN_RESOURCE_BYTES,
    MAX_PLUGIN_RESOURCES, MAX_PLUGIN_RESOURCES_BYTES, MAX_PRESENTATION_LANGUAGES, Manifest,
    ManifestError, NavigationBadgeType, PLUGIN_API_REQUEST_PREFIX, PLUGIN_RESOURCES_FILE,
    Permission, PluginEntry, PluginProgram, PluginResource, Repository, plugin_resource_bytes,
    valid_display_text, valid_display_title, valid_plugin_id, valid_plugin_resource_name,
    valid_presentation_language,
};
