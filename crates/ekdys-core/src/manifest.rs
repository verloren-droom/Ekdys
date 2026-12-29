use serde::{Deserialize, Serialize, de};
use std::{collections::HashSet, fmt};

mod capability;
mod contributions;
mod entry;
pub use entry::PluginEntry;
mod plugin_api;
mod repository;
mod resources;
pub use capability::Capability;
pub use contributions::{
    Contribution, MAX_CONTRIBUTIONS, NavigationBadgeType, valid_display_text, valid_display_title,
    valid_locale_tag,
};
pub use plugin_api::{ApiExport, ApiField, ApiScope, PLUGIN_API_REQUEST_PREFIX};
pub use repository::Repository;
pub use resources::{
    PluginProgram, PluginResource, RESOURCE_BLOCK_BYTES, ResourcePacks, ResourceReader,
    plugin_resource_bytes, valid_plugin_resource_name,
};

pub const MAX_MANIFEST_BYTES: usize = 16_384;
pub(crate) const MAX_PERMISSIONS: usize = 8;
pub const MAX_DEPENDENCIES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManifestError;

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid or unsupported manifest")
    }
}
impl std::error::Error for ManifestError {}

fn version_one<'de, D: de::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let n = f64::deserialize(d)?;
    if n == 1.0 {
        Ok(1)
    } else {
        Err(de::Error::custom("unsupported version"))
    }
}

fn read_resource_packs<'de, D: de::Deserializer<'de>>(
    d: D,
) -> Result<Option<ResourcePacks>, D::Error> {
    crate::JsonObject::<ResourcePacks>::deserialize(d).map(|value| Some(value.0))
}

fn read_optional_string<'de, D: de::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    #[serde(deserialize_with = "version_one")]
    pub format_version: u8,
    pub name: String,
    pub version: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_optional_string"
    )]
    pub author: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_optional_string"
    )]
    pub description: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_optional_string"
    )]
    pub repository: Option<String>,
    #[serde(deserialize_with = "version_one")]
    pub api_version: u8,
    pub target: String,
    pub main: PluginEntry,
    #[serde(deserialize_with = "crate::deserialize_objects")]
    pub permissions: Vec<Permission>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::deserialize_objects"
    )]
    pub dependencies: Vec<Dependency>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contributions: Vec<Contribution>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::deserialize_objects"
    )]
    pub resources: Vec<PluginResource>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_resource_packs"
    )]
    pub resource_packs: Option<ResourcePacks>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub name: String,
    pub version: String,
    pub required: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Permission {
    pub capability: Capability,
    pub scope: String,
    pub purpose: String,
    pub required: bool,
}

/// Validate a dotted plugin identifier.
pub fn valid_plugin_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.contains('.')
        && s.split('.').all(|part| {
            part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        if text.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError);
        }
        let crate::JsonObject(manifest) =
            serde_json::from_str::<crate::JsonObject<Self>>(text).map_err(|_| ManifestError)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.format_version != 1
            || self.api_version != 1
            || !valid_plugin_id(&self.name)
            || self
                .author
                .as_deref()
                .is_some_and(|name| !contributions::valid_display_title(name))
            || self
                .description
                .as_deref()
                .is_some_and(|description| !contributions::valid_display_text(description, 512))
            || self
                .repository
                .as_deref()
                .is_some_and(|value| Repository::parse(value).is_none())
            || crate::version_parts(&self.version).is_none()
            || !matches!(self.target.as_str(), "server" | "client")
            || self.permissions.len() > MAX_PERMISSIONS
            || self.dependencies.len() > MAX_DEPENDENCIES
            || plugin_resource_bytes(&self.resources).is_none()
            || self.resource_packs.is_some() == self.resources.is_empty()
            || self
                .resource_packs
                .as_ref()
                .is_some_and(|packs| !packs.valid())
        {
            return Err(ManifestError);
        }
        let mut seen = HashSet::new();
        for p in &self.permissions {
            if !p.capability.allows_declaration(&self.target, p.required)
                || !seen.insert(p.capability)
                || !valid_scope(p.capability, &p.scope)
                || p.purpose.len() > 256
                || p.purpose
                    .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                    .is_empty()
                || p.purpose.chars().any(char::is_control)
            {
                return Err(ManifestError);
            }
        }
        if seen.contains(&Capability::AccountInvoke) && !self.has_server_connection() {
            return Err(ManifestError);
        }
        let mut dependencies = HashSet::new();
        for dependency in &self.dependencies {
            if !valid_plugin_id(&dependency.name)
                || dependency.name == self.name
                || crate::version_parts(&dependency.version).is_none()
                || !dependencies.insert(dependency.name.as_str())
            {
                return Err(ManifestError);
            }
        }
        if let Some(scope) = self.api_import()
            && !dependencies.contains(scope.provider)
        {
            return Err(ManifestError);
        }
        self.validate_contributions()?;
        Ok(())
    }

    pub fn api_import(&self) -> Option<ApiScope<'_>> {
        let invoke = self
            .permissions
            .iter()
            .find(|p| p.capability == Capability::AppInvoke)?;
        ApiScope::parse(&invoke.scope)
    }

    pub fn api_export(&self, scope: ApiScope<'_>) -> Option<&ApiExport> {
        if self.name != scope.provider {
            return None;
        }
        self.contributions.iter().find_map(|item| match item {
            Contribution::ApiExport(export)
                if export.api == scope.api && export.operation == scope.operation =>
            {
                Some(export)
            }
            _ => None,
        })
    }
}

fn valid_scope(capability: Capability, scope: &str) -> bool {
    match capability {
        Capability::AppInvoke if ApiScope::parse(scope).is_some() => true,
        Capability::EventSubscribe | Capability::EventRead | Capability::AppInvoke => scope
            .strip_prefix("app:")
            .and_then(|s| s.strip_suffix("/main"))
            .is_some_and(valid_plugin_id),
        _ => scope == "self",
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn shared_examples_cover_every_permission() {
        let examples: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/plugin-manifests.json"
        ))
        .unwrap();
        let mut covered = HashSet::new();
        for case in examples
            .as_array()
            .unwrap()
            .iter()
            .filter(|case| case["valid"] == true)
        {
            let manifest = Manifest::parse(&case["manifest"].to_string()).unwrap();
            covered.extend(manifest.permissions.iter().map(|p| p.capability));
        }
        assert_eq!(covered, Capability::ALL.iter().copied().collect());
    }

    #[test]
    fn notification_permission_is_optional_and_client_only() {
        let manifest = serde_json::json!({
            "formatVersion": 1, "apiVersion": 1, "name": "dev.example.notice",
            "version": "0.1.1", "target": "client", "main": "plugin.js",
            "permissions": [{"capability": "client.notification.show", "required": false,
                "scope": "self", "purpose": "Show a system notification"}]
        });
        assert!(Manifest::parse(&manifest.to_string()).is_ok());
        for (field, value) in [
            ("required", serde_json::json!(true)),
            ("scope", serde_json::json!("app:dev.example.notice/main")),
        ] {
            let mut invalid = manifest.clone();
            invalid["permissions"][0][field] = value;
            assert!(Manifest::parse(&invalid.to_string()).is_err());
        }
        let mut server = manifest;
        server["target"] = serde_json::json!("server");
        assert!(Manifest::parse(&server.to_string()).is_err());
    }

    #[test]
    fn capabilities_have_exact_scopes_and_string_encoding() {
        for capability in [
            Capability::EventSubscribe,
            Capability::EventRead,
            Capability::AppInvoke,
        ] {
            assert!(valid_scope(capability, "app:dev.example.application/main"));
            for scope in [
                "self",
                "app:dev.example.application/other",
                "app:dev.example.application/*",
                "app:dev.example.application/main/",
                "app:Dev.example/main",
                "app:application/main",
            ] {
                assert!(!valid_scope(capability, scope));
            }
        }
        for &capability in Capability::ALL {
            if !matches!(
                capability,
                Capability::EventSubscribe | Capability::EventRead | Capability::AppInvoke
            ) {
                assert!(valid_scope(capability, "self"));
                for scope in ["all", "*", "app:dev.example.application/main", "self/"] {
                    assert!(!valid_scope(capability, scope));
                }
            }
            let text = serde_json::to_string(&capability).unwrap();
            assert_eq!(text, format!("\"{}\"", capability.as_str()));
            assert_eq!(
                serde_json::from_str::<Capability>(&text).unwrap(),
                capability
            );
            assert!(serde_json::from_str::<Capability>(&format!("{{{text}:null}}")).is_err());
        }
    }

    #[test]
    fn peer_capabilities_require_optional_self_scoped_client_declarations() {
        for capability in [Capability::PeerConnect, Capability::PeerListen] {
            let value = serde_json::json!({"formatVersion":1,"name":"dev.test.peer","version":"0.1.1",
                "apiVersion":1,"target":"client","main":"plugin.js",
                "permissions":[{"capability":capability,"scope":"self","purpose":"Exchange selected data","required":false}]});
            assert!(Manifest::parse(&value.to_string()).is_ok());
            for (field, replacement) in [
                ("target", serde_json::json!("server")),
                ("required", serde_json::json!(true)),
                ("scope", serde_json::json!("*")),
            ] {
                let mut invalid = value.clone();
                if field == "target" {
                    invalid[field] = replacement;
                } else {
                    invalid["permissions"][0][field] = replacement;
                }
                assert!(Manifest::parse(&invalid.to_string()).is_err());
            }
        }
    }
}
