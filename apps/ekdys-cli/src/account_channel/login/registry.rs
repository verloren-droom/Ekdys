//! Login admission for the local encrypted server registry.

use super::{
    Identity, LocalCipher, Login, Transport, parse_request, request, run_login, secret_text,
};
use crate::{
    server_profile::Control,
    servers::{DeviceLogin, HostPasswordLogin, PluginAccountTarget, Registry, RegistryKey},
};
use ekdys_core::{JsonObject, encoding::parse_hex};
use ekdys_package::Package;
use ekdys_peer::account::{DeviceSelection, password::UserSelection, session::AccountSession};
use serde::Deserialize;
use std::path::Path;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    #[serde(rename = "login")]
    Device {
        package: String,
        instance: String,
        authority: String,
        deployment: String,
        user: String,
        generation: String,
        device_key: String,
        #[serde(deserialize_with = "secret_text")]
        chain: Zeroizing<String>,
        #[serde(deserialize_with = "secret_text")]
        key: Zeroizing<String>,
    },
    Password {
        authority: String,
        deployment: String,
        user: String,
        #[serde(deserialize_with = "secret_text")]
        password: Zeroizing<String>,
        #[serde(default, deserialize_with = "nonempty_secret")]
        chain: Option<Zeroizing<String>>,
        #[serde(default, deserialize_with = "nonempty_secret")]
        key: Option<Zeroizing<String>>,
        #[serde(default)]
        target: Option<ekdys_core::JsonObject<Override>>,
    },
}

fn nonempty_secret<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Zeroizing<String>>, D::Error> {
    let value = secret_text(deserializer)?;
    if value.is_empty() {
        return Err(serde::de::Error::custom("empty TLS identity"));
    }
    Ok(Some(value))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Override {
    package: String,
    connection_sha256: String,
}

pub(super) struct RegisteredLogin<'a> {
    pub password: bool,
    pub live: bool,
    pub target: Option<&'a Target>,
    path: &'a Path,
    profile: &'a str,
    expected: &'a str,
    key: Option<RegistryKey>,
    user: String,
    authentication: Authentication<'a>,
    chain: Zeroizing<String>,
    tls_key: Zeroizing<String>,
}

enum Authentication<'a> {
    Device(DeviceSelection, &'a Package, String),
    Password(UserSelection, Zeroizing<String>),
}

pub(super) struct Target {
    package: Package,
    digest: String,
}

impl Target {
    fn read(target: Override) -> Result<Self, &'static str> {
        let path = Path::new(&target.package);
        if !path.is_absolute() || parse_hex::<32>(&target.connection_sha256).is_none() {
            return Err("server_binding_invalid");
        }
        Ok(Self {
            package: Package::read(path)?,
            digest: target.connection_sha256,
        })
    }

    pub(super) fn package(&self) -> &Package {
        &self.package
    }
}

pub fn run_registered(
    mode: &str,
    (path, profile, expected): (&Path, &str, &str),
    key: RegistryKey,
    cipher: &LocalCipher,
    channel: &mut dyn Transport,
    worker_path: super::WorkerPath,
) -> Result<(), &'static str> {
    let payload = request(channel, cipher)?;
    let login = parse_request::<Request>(&payload)?;
    drop(payload);
    let live = mode == "connect-account";
    let password_mode = mode != "login";
    let device_package;
    let (authority, deployment, user, generation, authentication, chain, tls_key, target) =
        match login {
            Request::Device {
                package,
                instance,
                authority,
                deployment,
                user,
                generation,
                device_key,
                chain,
                key,
            } if !password_mode => {
                let selection =
                    DeviceSelection::new(&authority, &deployment, &user, &generation, &device_key)?;
                device_package = Package::read(Path::new(&package))?;
                (
                    authority,
                    deployment,
                    user,
                    Some(generation),
                    Authentication::Device(selection, &device_package, instance),
                    chain,
                    key,
                    None,
                )
            }
            Request::Password {
                authority,
                deployment,
                user,
                password,
                chain,
                key,
                target,
            } if (target.is_none() || (live && chain.is_some()))
                && password_mode
                && chain.is_some() == key.is_some() =>
            {
                let selection = UserSelection::new(&authority, &deployment, &user)?;
                let target = target
                    .map(|JsonObject(target)| Target::read(target))
                    .transpose()?;
                (
                    authority,
                    deployment,
                    user,
                    None,
                    Authentication::Password(selection, password),
                    chain.unwrap_or_default(),
                    key.unwrap_or_default(),
                    target,
                )
            }
            _ => return Err("server_request_invalid"),
        };
    run_login(
        Identity {
            authority: &authority,
            deployment: &deployment,
            generation: generation.as_deref(),
        },
        Login::Registry(RegisteredLogin {
            password: password_mode,
            live,
            path,
            profile,
            expected,
            key: Some(key),
            user,
            authentication,
            chain,
            tls_key,
            target: target.as_ref(),
        }),
        Some(worker_path),
        cipher,
        channel,
    )
}

impl RegisteredLogin<'_> {
    pub(super) fn open(&mut self, control: &Control<'_>) -> Result<Registry, &'static str> {
        Registry::open(
            self.path,
            self.profile,
            self.expected,
            self.key.take().ok_or("server_registry_key_invalid")?,
            control,
        )
    }

    pub(super) fn connect<T>(
        self,
        registry: &Registry,
        control: &Control<'_>,
        sign: impl FnOnce(&[u8]) -> Result<[u8; 64], &'static str>,
        operation: impl FnOnce(
            &str,
            &mut AccountSession<'_, '_, '_>,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
        finished: impl FnOnce(T, &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let mut tls_key = self.tls_key;
        let key = Zeroizing::new(std::mem::take(&mut *tls_key).into_bytes());
        let operation = |session: &mut AccountSession<'_, '_, '_>,
                         current: &dyn Fn() -> Result<(), &'static str>| {
            operation(&self.user, session, current)
        };
        match self.authentication {
            Authentication::Password(selection, password) => registry.login_password(
                HostPasswordLogin {
                    selection: &selection,
                    chain: self.chain.as_bytes(),
                    key,
                    password,
                    target: self.target.map(|target| PluginAccountTarget {
                        package: &target.package,
                        connection_sha256: &target.digest,
                    }),
                },
                control,
                operation,
                finished,
            ),
            Authentication::Device(selection, package, instance) => registry.login(
                DeviceLogin {
                    package,
                    instance: &instance,
                    selection: &selection,
                    chain: self.chain.as_bytes(),
                    key,
                },
                control,
                sign,
                operation,
                finished,
            ),
        }
    }
}

pub(super) fn close(
    registry: Registry,
    result: Result<(), &'static str>,
) -> Result<(), &'static str> {
    match (result, registry.close()) {
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(_)) if error.contains("unknown") => {
            Err("server_registry_unknown_cleanup_failed")
        }
        (_, Err(_)) => Err("server_registry_cleanup_failed"),
        (Ok(()), Ok(())) => Ok(()),
    }
}
