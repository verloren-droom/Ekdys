//! Load one independently selected server startup configuration.

use crate::{bootstrap::credentials::BootstrapTrust, net};
use ekdys_core::{encoding::parse_hex, parse_json};
use ekdys_peer::admission::Rules;
use ring::digest::{SHA256, digest};
use serde::Deserialize;
use std::{
    ffi::OsStr,
    net::Ipv4Addr,
    path::{Component, Path, PathBuf},
};
use zeroize::Zeroizing;

const INVALID: &str = "startup_config_invalid";
const MAX_BYTES: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    certificate: String,
    private_key_file: String,
    configuration: String,
    checkpoint: String,
    bootstrap_public_key: String,
    configuration_sha256: String,
    worker: String,
    application: String,
    extension: Option<String>,
    storage: Option<Storage>,
    bind_address: Option<Ipv4Addr>,
    network_policy: Option<Rules>,
    #[serde(default)]
    runtime_limits: net::RuntimeLimits,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Storage {
    reference: String,
    sha256: String,
}

pub struct Selection {
    pub paths: Paths,
    pub trust: BootstrapTrust,
    pub bind: Ipv4Addr,
    pub network_policy: Option<Rules>,
    pub runtime_limits: net::RuntimeLimits,
}

pub struct Paths {
    pub certificate: PathBuf,
    pub private_key: PathBuf,
    pub configuration: PathBuf,
    pub checkpoint: PathBuf,
    pub worker: PathBuf,
    pub application: PathBuf,
    pub extension: Option<PathBuf>,
    pub storage: Option<StorageReference>,
}

pub struct StorageReference {
    pub path: PathBuf,
    pub sha256: String,
}

impl Selection {
    pub fn load(path: &Path, expected: &OsStr) -> Result<Self, &'static str> {
        let expected = parse_hex::<32>(expected.to_str().ok_or(INVALID)?).ok_or(INVALID)?;
        let path = std::path::absolute(path).map_err(|_| INVALID)?;
        let bytes = Zeroizing::new(
            ekdys_private::files::read(&path, MAX_BYTES, true)
                .map_err(|_| "startup_config_unavailable")?,
        );
        if digest(&SHA256, &bytes).as_ref() != expected {
            return Err("startup_config_mismatch");
        }
        resolve(&bytes, path.parent().ok_or(INVALID)?)
    }
}

fn resolve(bytes: &[u8], directory: &Path) -> Result<Selection, &'static str> {
    let value =
        parse_json(std::str::from_utf8(bytes).map_err(|_| INVALID)?).map_err(|_| INVALID)?;
    if !value.is_object()
        || value
            .get("bindAddress")
            .is_some_and(|address| !address.is_string())
        || value
            .get("networkPolicy")
            .is_some_and(|policy| !policy.is_object())
        || value
            .get("storage")
            .is_some_and(|storage| !storage.is_object())
        || value
            .get("extension")
            .is_some_and(|extension| !extension.is_string())
    {
        return Err(INVALID);
    }
    let config: Config = serde_json::from_value(value).map_err(|_| INVALID)?;
    let path = |value: &str| {
        if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
            return Err(INVALID);
        }
        let value = Path::new(value);
        if !value.is_absolute()
            && (value.has_root() || matches!(value.components().next(), Some(Component::Prefix(_))))
        {
            return Err(INVALID);
        }
        Ok(directory.join(value))
    };
    let storage = config
        .storage
        .map(|storage| {
            let path = path(&storage.reference)?;
            parse_hex::<32>(&storage.sha256).ok_or(INVALID)?;
            Ok(StorageReference {
                path,
                sha256: storage.sha256,
            })
        })
        .transpose()?;
    let paths = Paths {
        certificate: path(&config.certificate)?,
        private_key: path(&config.private_key_file)?,
        configuration: path(&config.configuration)?,
        checkpoint: path(&config.checkpoint)?,
        worker: path(&config.worker)?,
        application: path(&config.application)?,
        extension: config.extension.as_deref().map(path).transpose()?,
        storage,
    };
    let trust =
        BootstrapTrust::from_hex(&config.bootstrap_public_key, &config.configuration_sha256)
            .map_err(|_| INVALID)?;
    if let Some(rules) = &config.network_policy {
        rules.validate()?;
    }
    let bind = net::Config::resolve_bind_address(config.bind_address).map_err(|error| {
        if config.bind_address.is_some() {
            INVALID
        } else {
            error
        }
    })?;
    Ok(Selection {
        paths,
        trust,
        bind,
        network_policy: config.network_policy,
        runtime_limits: config.runtime_limits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"{"bindAddress":"127.0.0.1","certificate":"tls/cert.pem","privateKeyFile":"tls/key.pem",
        "configuration":"credentials.json","checkpoint":"checkpoint/current.json",
        "bootstrapPublicKey":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "configurationSha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "worker":"bin/worker","application":"plugins/example/dist/server"}"#;

    #[test]
    fn standard_configuration_resolves_paths_and_refuses_other_fields_or_shapes() {
        let directory = std::env::temp_dir().join("ekdys-startup");
        let selected = resolve(CONFIG.as_bytes(), &directory).unwrap();
        assert_eq!(selected.bind, Ipv4Addr::LOCALHOST);
        assert_eq!(selected.paths.certificate, directory.join("tls/cert.pem"));
        assert_eq!(selected.paths.worker, directory.join("bin/worker"));
        assert_eq!(
            selected.paths.application,
            directory.join("plugins/example/dist/server")
        );
        let mut configured = serde_json::from_str::<serde_json::Value>(CONFIG).unwrap();
        let worker = std::env::temp_dir().join("worker");
        configured["worker"] = worker.to_str().unwrap().into();
        configured["extension"] = "plugins/example/dist/extension".into();
        configured["storage"] = serde_json::json!({
            "reference": "encrypted/reference.json",
            "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
        });
        let selected = resolve(&serde_json::to_vec(&configured).unwrap(), &directory).unwrap();
        assert_eq!(selected.paths.worker, worker);
        assert_eq!(
            selected.paths.extension,
            Some(directory.join("plugins/example/dist/extension"))
        );
        assert_eq!(
            selected.paths.storage.unwrap().path,
            directory.join("encrypted/reference.json")
        );
        let configured = format!(
            r#"{{"networkPolicy":{{"allow":[],"deny":[],"maxConnections":null,"maxPerIp":2}},{}"#,
            &CONFIG[1..]
        );
        let rules = resolve(configured.as_bytes(), &directory)
            .unwrap()
            .network_policy
            .unwrap();
        assert_eq!(rules.max_connections, None);
        assert_eq!(rules.max_per_ip, 2);
        for field in [
            r#""networkPolicy":null"#,
            r#""networkPolicy":{"allow":[],"deny":[],"maxPerIp":2}"#,
            r#""worker":"/other""#,
            r#""privateKey":"secret""#,
            r#""storage":[]""#,
        ] {
            let invalid = format!("{{{field},{}", &CONFIG[1..]);
            assert_eq!(resolve(invalid.as_bytes(), &directory).err(), Some(INVALID));
        }
    }

    #[test]
    fn deployment_limits_are_optional_strict_and_independent_of_admission() {
        let dir = std::env::temp_dir();
        let parse = |limits: &str| {
            let text = format!(r#"{{"runtimeLimits":{limits},{}"#, &CONFIG[1..]);
            resolve(text.as_bytes(), &dir).map(|selection| selection.runtime_limits)
        };
        let defaults = resolve(CONFIG.as_bytes(), &dir).unwrap().runtime_limits;
        assert_eq!(parse("{}").unwrap(), defaults);
        let limits = parse(r#"{"workers":400,"acceptsPerSecond":120,"actorQueue":4294967295,"selectionWorkers":3,"outboundQueue":2,"messagesPerSecond":128,"inboundBytesPerSecond":524288,"loginsPerSecond":24}"#).unwrap();
        assert_eq!(limits.connections.workers.get(), 400);
        assert_eq!(limits.connections.accepts_per_second.get(), 120);
        assert_eq!(limits.actor_queue.get(), u32::MAX);
        assert_eq!(limits.selection_workers.get(), 3);
        assert_ne!(limits, defaults);
        for invalid in [
            "null",
            "[]",
            r#"{"connections":[]}"#,
            r#"{"workers":0}"#,
            r#"{"workers":null}"#,
            r#"{"acceptsPerSecond":-1}"#,
            r#"{"workers":1.5}"#,
            r#"{"actorQueue":4294967296}"#,
            r#"{"outboundQueue":1}"#,
            r#"{"actorQueue":0}"#,
            r#"{"selectionWorkers":0}"#,
            r#"{"selectionWorkers":null}"#,
            r#"{"messagesPerSecond":0}"#,
            r#"{"inboundBytesPerSecond":"1"}"#,
            r#"{"loginsPerSecond":null}"#,
            r#"{"messagesPerSecond":1,"messagesPerSecond":3}"#,
            r#"{"unknown":1}"#,
            r#"{"authentication":false}"#,
        ] {
            assert_eq!(parse(invalid), Err(INVALID), "{invalid}");
        }
    }

    #[test]
    fn listener_configuration_rejects_wildcard_public_and_link_local_addresses() {
        let directory = std::env::temp_dir().join("ekdys-startup");
        let mut value = serde_json::from_str::<serde_json::Value>(CONFIG).unwrap();
        value["bindAddress"] = serde_json::Value::Null;
        assert_eq!(
            resolve(&serde_json::to_vec(&value).unwrap(), &directory).err(),
            Some(INVALID)
        );
        for address in [
            "0.0.0.0",
            "8.8.8.8",
            "169.254.1.1",
            "192.0.2.1",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            value["bindAddress"] = address.into();
            assert_eq!(
                resolve(&serde_json::to_vec(&value).unwrap(), &directory).err(),
                Some(INVALID),
                "{address} must not create an exposed listener"
            );
        }
        for address in ["127.0.0.1", "10.0.0.8", "172.16.2.3", "192.168.1.5"] {
            value["bindAddress"] = address.into();
            let selected = resolve(&serde_json::to_vec(&value).unwrap(), &directory).unwrap();
            assert_eq!(selected.bind, address.parse::<Ipv4Addr>().unwrap());
        }
    }
}
