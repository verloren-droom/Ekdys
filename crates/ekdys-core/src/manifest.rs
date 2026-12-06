use serde::{Deserialize, Serialize, de};
use std::{collections::HashSet, fmt};

mod contributions;
mod entry;
pub use entry::PluginEntry;
mod plugin_api;
mod repository;
mod resources;
pub use contributions::{
    Contribution, MAX_CONTRIBUTIONS, MAX_PRESENTATION_LANGUAGES, NavigationBadgeType,
    valid_display_text, valid_display_title, valid_presentation_language,
};
pub use plugin_api::{ApiExport, ApiField, ApiScope, PLUGIN_API_REQUEST_PREFIX};
pub use repository::{GithubSource, Repository};
pub use resources::{
    MAX_PLUGIN_RESOURCE_BYTES, MAX_PLUGIN_RESOURCES, MAX_PLUGIN_RESOURCES_BYTES,
    PLUGIN_RESOURCES_FILE, PluginProgram, PluginResource, plugin_resource_bytes,
    valid_plugin_resource_name,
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

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize)]
pub enum Capability {
    #[serde(rename = "host.echo")]
    Echo,
    #[serde(rename = "host.media.decode")]
    MediaDecode,
    #[serde(rename = "host.status")]
    Status,
    #[serde(rename = "host.app.handle")]
    AppHandle,
    #[serde(rename = "host.event.subscribe")]
    EventSubscribe,
    #[serde(rename = "host.event.read")]
    EventRead,
    #[serde(rename = "host.app.invoke")]
    AppInvoke,
    #[serde(rename = "host.record.read")]
    RecordRead,
    #[serde(rename = "host.record.write")]
    RecordWrite,
    #[serde(rename = "host.storage.read")]
    StorageRead,
    #[serde(rename = "host.storage.write")]
    StorageWrite,
    #[serde(rename = "client.clipboard.read")]
    ClipboardRead,
    #[serde(rename = "client.clipboard.write")]
    ClipboardWrite,
    #[serde(rename = "client.peer.connect")]
    PeerConnect,
    #[serde(rename = "client.peer.listen")]
    PeerListen,
    #[serde(rename = "client.account.invoke")]
    AccountInvoke,
    #[serde(rename = "client.camera.capture")]
    CameraCapture,
    #[serde(rename = "client.microphone.record")]
    MicrophoneRecord,
    #[serde(rename = "client.bluetooth.scan")]
    BluetoothScan,
    #[serde(rename = "client.nfc.read")]
    NfcRead,
    #[serde(rename = "client.haptics.pulse")]
    HapticsPulse,
    #[serde(rename = "client.location.approximate")]
    LocationApproximate,
    #[serde(rename = "client.notification.show")]
    NotificationShow,
    #[serde(rename = "client.https.request")]
    HttpsRequest,
}
impl Capability {
    pub fn device_operation(self) -> bool {
        matches!(
            self,
            Self::ClipboardRead
                | Self::ClipboardWrite
                | Self::CameraCapture
                | Self::MicrophoneRecord
                | Self::BluetoothScan
                | Self::NfcRead
                | Self::HapticsPulse
                | Self::LocationApproximate
                | Self::HttpsRequest
                | Self::NotificationShow
        )
    }

    /// Client device authority cannot be carried by a server policy or target.
    pub fn client_only(self) -> bool {
        self.device_operation()
            || matches!(
                self,
                Self::PeerConnect | Self::PeerListen | Self::AccountInvoke
            )
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Echo => "host.echo",
            Self::MediaDecode => "host.media.decode",
            Self::Status => "host.status",
            Self::AppHandle => "host.app.handle",
            Self::EventSubscribe => "host.event.subscribe",
            Self::EventRead => "host.event.read",
            Self::AppInvoke => "host.app.invoke",
            Self::RecordRead => "host.record.read",
            Self::RecordWrite => "host.record.write",
            Self::StorageRead => "host.storage.read",
            Self::StorageWrite => "host.storage.write",
            Self::ClipboardRead => "client.clipboard.read",
            Self::ClipboardWrite => "client.clipboard.write",
            Self::PeerConnect => "client.peer.connect",
            Self::PeerListen => "client.peer.listen",
            Self::CameraCapture => "client.camera.capture",
            Self::MicrophoneRecord => "client.microphone.record",
            Self::BluetoothScan => "client.bluetooth.scan",
            Self::NfcRead => "client.nfc.read",
            Self::HapticsPulse => "client.haptics.pulse",
            Self::LocationApproximate => "client.location.approximate",
            Self::HttpsRequest => "client.https.request",
            Self::NotificationShow => "client.notification.show",
            Self::AccountInvoke => "client.account.invoke",
        }
    }
}

impl<'de> Deserialize<'de> for Capability {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // A derived unit enum also accepts {"host.echo": null}. The contract
        // requires a string in both manifests and returned actions.
        match String::deserialize(d)?.as_str() {
            "host.echo" => Ok(Self::Echo),
            "host.media.decode" => Ok(Self::MediaDecode),
            "host.status" => Ok(Self::Status),
            "host.app.handle" => Ok(Self::AppHandle),
            "host.event.subscribe" => Ok(Self::EventSubscribe),
            "host.event.read" => Ok(Self::EventRead),
            "host.app.invoke" => Ok(Self::AppInvoke),
            "host.record.read" => Ok(Self::RecordRead),
            "host.record.write" => Ok(Self::RecordWrite),
            "host.storage.read" => Ok(Self::StorageRead),
            "host.storage.write" => Ok(Self::StorageWrite),
            "client.clipboard.read" => Ok(Self::ClipboardRead),
            "client.clipboard.write" => Ok(Self::ClipboardWrite),
            "client.peer.connect" => Ok(Self::PeerConnect),
            "client.peer.listen" => Ok(Self::PeerListen),
            "client.camera.capture" => Ok(Self::CameraCapture),
            "client.microphone.record" => Ok(Self::MicrophoneRecord),
            "client.bluetooth.scan" => Ok(Self::BluetoothScan),
            "client.nfc.read" => Ok(Self::NfcRead),
            "client.haptics.pulse" => Ok(Self::HapticsPulse),
            "client.location.approximate" => Ok(Self::LocationApproximate),
            "client.https.request" => Ok(Self::HttpsRequest),
            "client.notification.show" => Ok(Self::NotificationShow),
            "client.account.invoke" => Ok(Self::AccountInvoke),
            _ => Err(de::Error::custom("unsupported capability")),
        }
    }
}

fn version_one<'de, D: de::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let n = f64::deserialize(d)?;
    if n == 1.0 {
        Ok(1)
    } else {
        Err(de::Error::custom("unsupported version"))
    }
}

fn read_optional_string<'de, D: de::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    #[serde(deserialize_with = "version_one")]
    pub format_version: u8,
    pub id: String,
    pub version: String,
    pub publisher: String,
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
    pub entry: PluginEntry,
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
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub id: String,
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

/// Validate the bounded dotted namespace shared by plugin and publisher IDs.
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
            || !valid_plugin_id(&self.id)
            || !valid_plugin_id(&self.publisher)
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
        {
            return Err(ManifestError);
        }
        let mut seen = HashSet::new();
        for p in &self.permissions {
            let client = p.capability.client_only();
            if p.capability != Capability::Echo && client != (self.target == "client")
                || (p.capability.device_operation()
                    && !matches!(
                        p.capability,
                        Capability::ClipboardRead | Capability::ClipboardWrite
                    )
                    || matches!(
                        p.capability,
                        Capability::PeerConnect | Capability::PeerListen
                    ))
                    && p.required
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
            if !valid_plugin_id(&dependency.id)
                || dependency.id == self.id
                || crate::version_parts(&dependency.version).is_none()
                || !dependencies.insert(dependency.id.as_str())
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
        if self.id != scope.provider {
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
        Capability::Echo
        | Capability::Status
        | Capability::MediaDecode
        | Capability::AppHandle
        | Capability::RecordRead
        | Capability::RecordWrite
        | Capability::StorageRead
        | Capability::StorageWrite
        | Capability::ClipboardRead
        | Capability::ClipboardWrite
        | Capability::PeerConnect
        | Capability::PeerListen
        | Capability::CameraCapture
        | Capability::MicrophoneRecord
        | Capability::BluetoothScan
        | Capability::NfcRead
        | Capability::HapticsPulse
        | Capability::LocationApproximate
        | Capability::HttpsRequest
        | Capability::NotificationShow
        | Capability::AccountInvoke => scope == "self",
        Capability::AppInvoke if ApiScope::parse(scope).is_some() => true,
        Capability::EventSubscribe | Capability::EventRead | Capability::AppInvoke => scope
            .strip_prefix("app:")
            .and_then(|s| s.strip_suffix("/main"))
            .is_some_and(valid_plugin_id),
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn notification_permission_is_optional_and_client_only() {
        let manifest = serde_json::json!({
            "formatVersion": 1, "apiVersion": 1, "id": "dev.example.notice",
            "publisher": "dev.example", "version": "0.1.1", "target": "client", "entry": "plugin.js",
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
        for capability in [
            Capability::Echo,
            Capability::Status,
            Capability::AppHandle,
            Capability::RecordRead,
            Capability::RecordWrite,
            Capability::StorageRead,
            Capability::StorageWrite,
            Capability::ClipboardRead,
            Capability::ClipboardWrite,
            Capability::PeerConnect,
            Capability::PeerListen,
        ] {
            assert!(valid_scope(capability, "self"));
            for scope in ["all", "*", "app:dev.example.application/main", "self/"] {
                assert!(!valid_scope(capability, scope));
            }
        }
        for capability in [
            Capability::Echo,
            Capability::Status,
            Capability::AppHandle,
            Capability::EventSubscribe,
            Capability::EventRead,
            Capability::AppInvoke,
            Capability::RecordRead,
            Capability::RecordWrite,
            Capability::StorageRead,
            Capability::StorageWrite,
            Capability::ClipboardRead,
            Capability::ClipboardWrite,
            Capability::PeerConnect,
            Capability::PeerListen,
        ] {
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
            let value = serde_json::json!({"formatVersion":1,"id":"dev.test.peer","version":"0.1.1",
                "publisher":"dev.test","apiVersion":1,"target":"client","entry":"plugin.js",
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
