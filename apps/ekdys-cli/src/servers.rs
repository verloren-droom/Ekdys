//! CLI-owned server selection; remote account authority stays in the directory.
mod email;
mod management;
pub use management::{AdministratorLogin, ManagementClient};
pub mod local;
mod policy;
mod profile;
mod session;
use crate::https;
use ekdys_core::{
    encoding::{decode_hex, encode_hex, parse_hex},
    valid_plugin_id,
};
use ekdys_package::Package;
use ekdys_private::{envelope::ConfidentialKey, publication::Target};
pub struct ServerAccess<'a> {
    pub server: &'a str,
    pub chain: &'a [u8],
    pub key: Zeroizing<Vec<u8>>,
}
use policy::RegistryPolicy;
pub use profile::ServerProfile;
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
pub use session::{DeviceLogin, HostPasswordLogin, PasswordLogin, PluginAccountTarget};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Instant,
};
use zeroize::Zeroizing;
const PLAIN_BYTES: usize = 262144;
const DOMAIN: &[u8] = b"Ekdys server registry\0\x01";
pub const RECORD_CHARS: usize = (PLAIN_BYTES + 48) * 2;
pub struct RegistryKey(ConfidentialKey);
impl RegistryKey {
    pub fn new(bytes: Zeroizing<[u8; 32]>) -> Result<Self, &'static str> {
        let key = ConfidentialKey::new(bytes);
        if key.matches_key(&[0; 32]) {
            return Err("server_registry_key_invalid");
        }
        Ok(Self(key))
    }
}
/// A caller-owned absolute deadline and local cancellation observation.
pub struct Control<'a> {
    deadline: Instant,
    cancelled: &'a dyn Fn() -> bool,
    traffic: Option<&'a ekdys_peer::Traffic>,
    live: Option<&'a ekdys_peer::account::live::Lifetime>,
}
impl<'a> Control<'a> {
    pub fn new(deadline: Instant, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            deadline,
            cancelled,
            traffic: None,
            live: None,
        }
    }
    pub fn with_traffic(mut self, traffic: &'a ekdys_peer::Traffic) -> Self {
        self.traffic = Some(traffic);
        self
    }
    pub fn for_live(
        lifetime: &'a ekdys_peer::account::live::Lifetime,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Self {
        Self {
            live: Some(lifetime),
            ..Self::new(lifetime.end(), cancelled)
        }
    }
    fn deadline(&self) -> Instant {
        self.live
            .map_or(self.deadline, |lifetime| lifetime.deadline())
    }
    pub fn check(&self) -> Result<(), &'static str> {
        if (self.cancelled)() {
            Err("server_cancelled")
        } else if Instant::now() >= self.deadline() {
            Err("server_deadline_exceeded")
        } else {
            Ok(())
        }
    }
}
impl https::Control for Control<'_> {
    fn deadline(&self) -> Instant {
        self.deadline()
    }
    fn check(&self) -> Result<(), &'static str> {
        self.check()
    }
    fn traffic(&self) -> Option<&ekdys_peer::Traffic> {
        self.traffic
    }
}
fn hash(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes).as_ref().try_into().expect("SHA256")
}
fn stamp(file: &File) -> Result<(u64, u64), &'static str> {
    let m = file.metadata().map_err(|_| "server_registry_unavailable")?;
    Ok((m.dev(), m.ino()))
}
fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    instance: String,
    package: String,
    package_sha256: String,
    route: Destination,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "mode",
    content = "server",
    rename_all = "lowercase",
    deny_unknown_fields
)]
enum Destination {
    Default,
    Server(String),
    Local,
}
impl Drop for Destination {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        if let Self::Server(server) = self {
            server.zeroize();
        }
    }
}
impl Drop for Binding {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.instance.zeroize();
        self.package.zeroize();
        self.package_sha256.zeroize();
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Configuration {
    version: u8,
    revision: u64,
    servers: Vec<ServerProfile>,
    default: Option<String>,
    bindings: Vec<Binding>,
}
impl Drop for Configuration {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        if let Some(server) = &mut self.default {
            server.zeroize();
        }
    }
}
impl Configuration {
    fn default_server(&self) -> Result<&ServerProfile, &'static str> {
        self.server(self.default.as_deref().ok_or("server_default_missing")?)
    }

    fn server(&self, id: &str) -> Result<&ServerProfile, &'static str> {
        self.servers
            .iter()
            .find(|s| s.id() == id)
            .ok_or("server_not_found")
    }
    fn validate(&self) -> Result<(), &'static str> {
        if self.version != 1
            || self.revision == 0
            || self.servers.len() > 8
            || self.bindings.len() > 64
        {
            return Err("server_registry_invalid");
        }
        for (i, s) in self.servers.iter().enumerate() {
            s.validate()?;
            if self.servers[..i].iter().any(|other| other.id() == s.id()) {
                return Err("server_registry_invalid");
            }
        }
        if let Some(default) = &self.default {
            self.server(default)?;
        }
        for (i, b) in self.bindings.iter().enumerate() {
            if !identifier(&b.instance)
                || !valid_plugin_id(&b.package)
                || parse_hex::<32>(&b.package_sha256).is_none()
                || self.bindings[..i]
                    .iter()
                    .any(|other| other.instance == b.instance)
            {
                return Err("server_registry_invalid");
            }
            if let Destination::Server(server) = &b.route {
                self.server(server)?;
            }
        }
        Ok(())
    }
    fn details(&self, sha256: String) -> serde_json::Value {
        serde_json::json!({"sha256":sha256,"revision":self.revision,"default":self.default,
            "servers":self.servers.iter().map(ServerProfile::details).collect::<Vec<_>>(),"bindings":self.bindings})
    }
}
struct Active {
    target: Target<RegistryPolicy>,
    path: PathBuf,
    source: Option<File>,
    key: RegistryKey,
    profile: [u8; 32],
    hash: [u8; 32],
    configuration: Configuration,
}
impl Active {
    fn selected(
        &self,
        package: &Package,
        instance: &str,
        control: &Control<'_>,
    ) -> Result<&ServerProfile, &'static str> {
        self.current(control)?;
        if !identifier(instance) || package.manifest().target != "client" {
            return Err("server_binding_invalid");
        }
        let binding = self
            .configuration
            .bindings
            .iter()
            .find(|b| b.instance == instance);
        if let Some(binding) = binding
            && (binding.package != package.manifest().id
                || binding.package_sha256 != encode_hex(package.sha256()))
        {
            return Err("server_binding_package_changed");
        }
        match binding.map(|b| &b.route) {
            Some(Destination::Local) => Err("server_binding_local"),
            Some(Destination::Server(server)) => self.configuration.server(server),
            Some(Destination::Default) | None => self.configuration.default_server(),
        }
    }
    fn current(&self, control: &Control<'_>) -> Result<(), &'static str> {
        control.check()?;
        let observed = Target::open(&self.path, RegistryPolicy)?;
        if stamp(&observed.directory)? != stamp(&self.target.directory)? {
            return Err("server_registry_changed");
        }
        if let Some(source) = &self.source {
            let (file, bytes) = observed.read()?;
            if stamp(&file)? != stamp(source)? || hash(bytes.as_bytes()) != self.hash {
                return Err("server_registry_changed");
            }
        } else if observed.exists()? {
            return Err("server_registry_exists");
        }
        control.check()
    }
}
/// Retains the sole cooperative writer lease. Current hashes are independent input.
pub struct Registry(Option<Active>);
pub enum Change<'a> {
    Add(ServerProfile),
    Replace(ServerProfile),
    Default(Option<&'a str>),
    Bind {
        package: &'a Package,
        instance: &'a str,
        destination: &'a str,
    },
    Unbind(&'a str),
    Remove(&'a str),
}
pub struct Prepared<'a> {
    registry: &'a mut Registry,
    configuration: Configuration,
    ciphertext: String,
    hash: [u8; 32],
}
impl Registry {
    pub fn initialize(
        path: &Path,
        profile: &str,
        key: RegistryKey,
        control: &Control<'_>,
    ) -> Result<Self, &'static str> {
        Self::load(path, profile, None, key, control)
    }
    pub fn open(
        path: &Path,
        profile: &str,
        expected: &str,
        key: RegistryKey,
        control: &Control<'_>,
    ) -> Result<Self, &'static str> {
        let expected = parse_hex(expected).ok_or("server_registry_hash_invalid")?;
        Self::load(path, profile, Some(expected), key, control)
    }
    fn load(
        path: &Path,
        profile: &str,
        expected: Option<[u8; 32]>,
        key: RegistryKey,
        control: &Control<'_>,
    ) -> Result<Self, &'static str> {
        control.check()?;
        let profile = parse_hex(profile)
            .filter(|v| *v != [0; 32])
            .ok_or("server_registry_profile_invalid")?;
        let target = Target::open(path, RegistryPolicy)?;
        target.lock()?;
        let (source, configuration, hash) = if let Some(expected) = expected {
            let (source, ciphertext) = target.read()?;
            if hash(ciphertext.as_bytes()) != expected {
                return Err("server_registry_hash_mismatch");
            }
            let mut envelope = Zeroizing::new(vec![0; PLAIN_BYTES + 48]);
            if ciphertext.len() != RECORD_CHARS {
                return Err("server_registry_invalid");
            }
            decode_hex(&ciphertext, &mut envelope).ok_or("server_registry_invalid")?;
            let mut plain = Zeroizing::new(vec![0; PLAIN_BYTES + 16]);
            let body = key
                .0
                .open_payload(DOMAIN, &profile, &envelope, &mut plain)
                .map_err(|_| "server_registry_authentication")?;
            let length = u32::from_be_bytes(body[..4].try_into().expect("fixed envelope")) as usize;
            if length > PLAIN_BYTES - 4 || body[4 + length..].iter().any(|b| *b != 0) {
                return Err("server_registry_invalid");
            }
            if body[4..4 + length]
                .iter()
                .find(|byte| !byte.is_ascii_whitespace())
                != Some(&b'{')
            {
                return Err("server_registry_invalid");
            }
            let configuration: Configuration = serde_json::from_slice(&body[4..4 + length])
                .map_err(|_| "server_registry_invalid")?;
            configuration.validate()?;
            target
                .synchronize(&source)
                .map_err(|_| "server_registry_failed")?;
            (Some(source), configuration, expected)
        } else {
            if target.exists()? {
                return Err("server_registry_exists");
            }
            (
                None,
                Configuration {
                    version: 1,
                    revision: 0,
                    servers: Vec::new(),
                    default: None,
                    bindings: Vec::new(),
                },
                [0; 32],
            )
        };
        let active = Active {
            target,
            path: path.into(),
            source,
            key,
            profile,
            hash,
            configuration,
        };
        active.current(control)?;
        Ok(Self(Some(active)))
    }
    pub fn default_connection(
        &self,
        control: &Control<'_>,
    ) -> Result<serde_json::Value, &'static str> {
        let active = self.0.as_ref().ok_or("server_registry_retired")?;
        active.current(control)?;
        Ok(active
            .configuration
            .default_server()?
            .connection_reference())
    }

    pub fn plugin_route(
        &self,
        package: &Package,
        destination: Option<&str>,
        control: &Control<'_>,
    ) -> Result<serde_json::Value, &'static str> {
        let active = self.0.as_ref().ok_or("server_registry_retired")?;
        active.current(control)?;
        let manifest = package.manifest();
        if !manifest.has_server_connection() {
            return Err("server_binding_invalid");
        }
        let configuration = &active.configuration;
        let default = configuration.default_server().ok();
        let binding = configuration
            .bindings
            .iter()
            .find(|binding| binding.instance == manifest.id);
        let selected = match binding {
            Some(binding) if binding.package != manifest.id => {
                return Err("server_binding_invalid");
            }
            Some(binding) if binding.package_sha256 != encode_hex(package.sha256()) => None,
            Some(binding) => match &binding.route {
                Destination::Default => Some("default"),
                Destination::Server(server) => Some(server.as_str()),
                Destination::Local => None,
            },
            None => Some("default"),
        };
        if let Some(destination) = destination {
            match destination {
                "default" => {
                    configuration.default_server()?;
                }
                "local" => return Err("server_binding_invalid"),
                id => {
                    let server = configuration.server(id)?;
                    if default.is_some_and(|current| current.id() == server.id()) {
                        return Err("server_binding_invalid");
                    }
                }
            }
        }
        Ok(serde_json::json!({
            "selected": selected,
            "defaultOrigin": default.map(ServerProfile::origin),
            "servers": configuration.servers.iter()
                .filter(|server| {
                    selected == Some(server.id()) || default.is_none_or(|current| server.id() != current.id())
                })
                .map(|server| serde_json::json!({"id": server.id(), "origin": server.origin()})).collect::<Vec<_>>()
        }))
    }

    pub fn details(&self, control: &Control<'_>) -> Result<serde_json::Value, &'static str> {
        let active = self.0.as_ref().ok_or("server_registry_retired")?;
        active.current(control)?;
        Ok(active.configuration.details(encode_hex(&active.hash)))
    }
    pub fn prepare(
        &mut self,
        change: Option<Change<'_>>,
        control: &Control<'_>,
    ) -> Result<Prepared<'_>, &'static str> {
        let active = self.0.as_ref().ok_or("server_registry_retired")?;
        active.current(control)?;
        if change.is_none() && active.source.is_some() {
            return Err("server_change_required");
        }
        let mut configuration = active.configuration.clone();
        if let Some(change) = change {
            match change {
                Change::Add(server) => {
                    if configuration.servers.iter().any(|s| s.id() == server.id()) {
                        return Err("server_already_exists");
                    }
                    configuration.servers.push(server);
                }
                Change::Replace(server) => {
                    let existing = configuration
                        .servers
                        .iter_mut()
                        .find(|s| s.id() == server.id())
                        .ok_or("server_not_found")?;
                    *existing = server;
                }
                Change::Default(default) => {
                    configuration.default = default.map(str::to_owned);
                }
                Change::Bind {
                    package,
                    instance,
                    destination,
                } => {
                    if !identifier(instance) || package.manifest().target != "client" {
                        return Err("server_binding_invalid");
                    }
                    let route = match destination {
                        "local" => Destination::Local,
                        "default" => {
                            configuration
                                .default
                                .as_ref()
                                .ok_or("server_default_missing")?;
                            Destination::Default
                        }
                        id => Destination::Server(id.to_owned()),
                    };
                    let binding = Binding {
                        instance: instance.into(),
                        package: package.manifest().id.clone(),
                        package_sha256: encode_hex(package.sha256()),
                        route,
                    };
                    if let Some(existing) = configuration
                        .bindings
                        .iter_mut()
                        .find(|b| b.instance == instance)
                    {
                        *existing = binding;
                    } else {
                        configuration.bindings.push(binding);
                    }
                }
                Change::Unbind(instance) => {
                    let index = configuration
                        .bindings
                        .iter()
                        .position(|b| b.instance == instance)
                        .ok_or("server_binding_missing")?;
                    configuration.bindings.remove(index);
                }
                Change::Remove(id) => {
                    if configuration.default.as_deref() == Some(id)
                        || configuration
                            .bindings
                            .iter()
                            .any(|b| matches!(&b.route,Destination::Server(server) if server==id))
                    {
                        return Err("server_in_use");
                    }
                    let index = configuration
                        .servers
                        .iter()
                        .position(|s| s.id() == id)
                        .ok_or("server_not_found")?;
                    configuration.servers.remove(index);
                }
            }
        }
        configuration.revision = configuration
            .revision
            .checked_add(1)
            .ok_or("server_revision_exhausted")?;
        configuration.validate()?;
        let json = Zeroizing::new(
            serde_json::to_vec(&configuration).map_err(|_| "server_registry_invalid")?,
        );
        if json.len() > PLAIN_BYTES - 4 {
            return Err("server_registry_full");
        }
        let mut plain = Zeroizing::new(vec![0; PLAIN_BYTES]);
        plain[..4].copy_from_slice(&(json.len() as u32).to_be_bytes());
        plain[4..4 + json.len()].copy_from_slice(&json);
        let mut envelope = vec![0; PLAIN_BYTES + 48];
        active
            .key
            .0
            .seal_payload(DOMAIN, &active.profile, &mut plain, &mut envelope)
            .map_err(|_| "server_registry_failed")?;
        let ciphertext = encode_hex(&envelope);
        let hash = hash(ciphertext.as_bytes());
        active.current(control)?;
        Ok(Prepared {
            registry: self,
            configuration,
            ciphertext,
            hash,
        })
    }
    /// A transport probe, never account authentication or a business operation.
    pub fn probe(
        &self,
        package: &Package,
        instance: &str,
        control: &Control<'_>,
    ) -> Result<serde_json::Value, &'static str> {
        let active = self.0.as_ref().ok_or("server_registry_retired")?;
        let server = active.selected(package, instance, control)?;
        // Both original local cancellation and the retained configuration remain
        // authoritative during handshake, before GET and at result delivery.
        struct ProbeControl<'a, 'b> {
            active: &'a Active,
            control: &'a Control<'b>,
        }
        impl https::Control for ProbeControl<'_, '_> {
            fn deadline(&self) -> Instant {
                self.control.deadline
            }
            fn check(&self) -> Result<(), &'static str> {
                self.control.check()
            }
            fn before_request(&self) -> Result<(), &'static str> {
                self.active.current(self.control)
            }
        }
        let controlled = ProbeControl { active, control };
        server.check_connection(&controlled)?;
        active.current(control)?;
        Ok(
            serde_json::json!({"server":server.id(),"transport":"ready","accountAuthenticated":false}),
        )
    }
    pub fn close(mut self) -> Result<(), &'static str> {
        if let Some(active) = self.0.take() {
            active.target.release()?;
        }
        Ok(())
    }
}
impl Prepared<'_> {
    pub fn digest(&self) -> String {
        encode_hex(&self.hash)
    }

    pub fn details(&self) -> serde_json::Value {
        self.configuration.details(self.digest())
    }
    pub fn commit(
        self,
        confirmed: &str,
        control: &Control<'_>,
    ) -> Result<serde_json::Value, &'static str> {
        if parse_hex::<32>(confirmed) != Some(self.hash) {
            return Err("server_registry_confirmation");
        }
        let result = (|| {
            let active = self.registry.0.as_ref().ok_or("server_registry_retired")?;
            active.current(control)?;
            let check = || active.current(control);
            if active.source.is_some() {
                active
                    .target
                    .replace_checked(self.ciphertext.as_bytes(), &check)?;
            } else {
                active
                    .target
                    .create_checked(self.ciphertext.as_bytes(), &check)?;
            }
            let (source, bytes) = active
                .target
                .read()
                .map_err(|_| "server_registry_unknown")?;
            if hash(bytes.as_bytes()) != self.hash {
                return Err("server_registry_unknown");
            }
            let active = self.registry.0.as_mut().expect("retained owner");
            active.source = Some(source);
            active.hash = self.hash;
            active.configuration = self.configuration;
            active
                .current(control)
                .map_err(|_| "server_registry_unknown")?;
            Ok(active.configuration.details(encode_hex(&active.hash)))
        })();
        if let Err(error) = result {
            if let Some(active) = self.registry.0.take()
                && active.target.release().is_err()
            {
                return Err(if error.contains("unknown") {
                    "server_registry_unknown_cleanup_failed"
                } else {
                    "server_registry_cleanup_failed"
                });
            }
            return Err(error);
        }
        result
    }
}
#[cfg(test)]
mod tests;
