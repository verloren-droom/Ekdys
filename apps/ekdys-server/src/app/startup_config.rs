//! Resolve one independently selected snapshot of standard startup arguments.

use ekdys_core::{encoding::parse_hex, parse_json};
use ring::digest::{SHA256, digest};
use serde::Deserialize;
use std::{ffi::OsString, net::Ipv4Addr, path::Path};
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
    network_policy: Option<ekdys_peer::admission::Rules>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Storage {
    reference: String,
    sha256: String,
}

type Resolved = (
    Vec<OsString>,
    Ipv4Addr,
    Option<ekdys_peer::admission::Rules>,
);

pub(super) fn load(arguments: &[OsString]) -> Result<Resolved, &'static str> {
    let [path, expected] = arguments else {
        return Err(INVALID);
    };
    let expected = parse_hex::<32>(expected.to_str().ok_or(INVALID)?).ok_or(INVALID)?;
    let path = std::path::absolute(Path::new(path)).map_err(|_| INVALID)?;
    let bytes = Zeroizing::new(
        ekdys_private::files::read(&path, MAX_BYTES, true)
            .map_err(|_| "startup_config_unavailable")?,
    );
    if digest(&SHA256, &bytes).as_ref() != expected {
        return Err("startup_config_mismatch");
    }
    resolve(&bytes, path.parent().ok_or(INVALID)?)
}

fn resolve(bytes: &[u8], directory: &Path) -> Result<Resolved, &'static str> {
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
        Ok(directory.join(value).into_os_string())
    };
    let hash = |value: String| {
        parse_hex::<32>(&value).ok_or(INVALID)?;
        Ok::<_, &'static str>(OsString::from(value))
    };

    let mut arguments = vec![OsString::from("--serve")];
    if let Some(storage) = config.storage {
        arguments.extend([
            "--storage".into(),
            path(&storage.reference)?,
            hash(storage.sha256)?,
        ]);
    }
    arguments.extend([
        path(&config.certificate)?,
        path(&config.private_key_file)?,
        path(&config.configuration)?,
        path(&config.checkpoint)?,
        hash(config.bootstrap_public_key)?,
        hash(config.configuration_sha256)?,
        path(&config.worker)?,
        path(&config.application)?,
    ]);
    if let Some(extension) = config.extension {
        arguments.push(path(&extension)?);
    }
    if let Some(rules) = &config.network_policy {
        rules.validate()?;
    }
    let bind =
        ekdys_server::net::Config::resolve_bind_address(config.bind_address).map_err(|error| {
            if config.bind_address.is_some() {
                INVALID
            } else {
                error
            }
        })?;
    Ok((arguments, bind, config.network_policy))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_configuration_resolves_paths_and_refuses_other_fields_or_shapes() {
        let raw = br#"{"bindAddress":"127.0.0.1","certificate":"tls/cert.pem","privateKeyFile":"tls/key.pem",
                  "configuration":"credentials.json","checkpoint":"checkpoint/current.json",
                  "bootstrapPublicKey":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                  "configurationSha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                  "worker":"/bin/worker","application":"plugins/example/dist/server"}"#;
        let directory = Path::new("/test");
        let (args, bind, _) = resolve(raw, directory).unwrap();
        assert_eq!(bind, Ipv4Addr::LOCALHOST);
        assert_eq!(args[0], "--serve");
        assert_eq!(args[1], "/test/tls/cert.pem");
        assert_eq!(args[7], "/bin/worker");
        assert_eq!(args[8], "/test/plugins/example/dist/server");
        let text = std::str::from_utf8(raw).unwrap();
        let configured = format!(
            r#"{{"networkPolicy":{{"allow":[],"deny":[],"maxConnections":null,"maxPerIp":2}},{}"#,
            &text[1..]
        );
        let (_, _, rules) = resolve(configured.as_bytes(), directory).unwrap();
        let rules = rules.unwrap();
        assert_eq!(rules.max_connections, None);
        assert_eq!(rules.max_per_ip, 2);
        for field in [
            r#""networkPolicy":null"#,
            r#""networkPolicy":{"allow":[],"deny":[],"maxPerIp":2}"#,
            r#""worker":"/other""#,
            r#""privateKey":"secret""#,
            r#""storage":[]""#,
        ] {
            let invalid = format!("{{{field},{}", &text[1..]);
            assert_eq!(resolve(invalid.as_bytes(), directory), Err(INVALID));
        }
    }

    #[test]
    fn listener_configuration_rejects_wildcard_public_and_link_local_addresses() {
        let raw = br#"{"bindAddress":"127.0.0.1","certificate":"tls/cert.pem","privateKeyFile":"tls/key.pem",
                  "configuration":"credentials.json","checkpoint":"checkpoint/current.json",
                  "bootstrapPublicKey":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                  "configurationSha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                  "worker":"/bin/worker","application":"plugins/example/dist/server"}"#;
        let mut value = serde_json::from_slice::<serde_json::Value>(raw).unwrap();
        value["bindAddress"] = serde_json::Value::Null;
        assert_eq!(
            resolve(&serde_json::to_vec(&value).unwrap(), Path::new("/test")),
            Err(INVALID)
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
                resolve(&serde_json::to_vec(&value).unwrap(), Path::new("/test")),
                Err(INVALID),
                "{address} must not create an exposed listener"
            );
        }
        for address in ["127.0.0.1", "10.0.0.8", "172.16.2.3", "192.168.1.5"] {
            value["bindAddress"] = address.into();
            let (_, selected, _) =
                resolve(&serde_json::to_vec(&value).unwrap(), Path::new("/test")).unwrap();
            assert_eq!(selected, address.parse::<Ipv4Addr>().unwrap());
        }
    }
}
