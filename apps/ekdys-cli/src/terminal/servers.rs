//! Trusted local controller; confidential fields never appear in argv or stdout.
mod console;
mod devices;
mod email;
mod login;
mod management;
mod media;
mod rotation;
use super::write_stdout;
use ekdys_cli::servers::{
    Change, Control, Registry, RegistryKey, ServerProfile,
    local::{LocalCipher, MAX_MESSAGE_BYTES},
};
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_executor::local_channel::LocalChannel;
use ekdys_package::Package;
use serde::Deserialize;
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::fd::AsFd,
    path::Path,
};
use zeroize::Zeroizing;
const USAGE: &str = "ekdys-cli server init RECORD PROFILE\n\
ekdys-cli server change RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server show|show-default RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server plugin-route RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server check-connection|inspect-connection PROFILE\n\
ekdys-cli server probe RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server login RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server login-password RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server connect-account RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server connect-public-account CONNECTION_SHA256\n\
ekdys-cli server manage-public CONNECTION_SHA256\n\
ekdys-cli server register-public CONNECTION_SHA256\n\
ekdys-cli server devices RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server rotate-password RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server email RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server manage RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server preview-media RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server terminal --help\n\
verified same-UID anonymous socketpair: root32; change/probe then encrypted JSON length32+envelope\n\
change operations: add, replace, default, bind, unbind, remove; all configuration fields use confidential input\n\
responses: tag1+len32+encrypted candidate, confirm sha256 as32 bytes, tag2+len32+encrypted result\n\
probe verifies transport only; no login, grants, alternate server, P2P fallback or replay\n";
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
enum Request<'a> {
    Add(#[serde(borrow)] ProfileRequest<'a>),
    Replace(#[serde(borrow)] ProfileRequest<'a>),
    Default {
        server: Option<&'a str>,
    },
    Bind {
        package: &'a str,
        instance: &'a str,
        server: &'a str,
    },
    Unbind {
        instance: &'a str,
    },
    Remove {
        server: &'a str,
    },
    Probe {
        package: &'a str,
        instance: &'a str,
    },
    #[serde(rename = "plugin-route")]
    PluginRoute {
        package: &'a str,
        sha256: &'a str,
        server: Option<&'a str>,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileRequest<'a> {
    id: &'a str,
    origin: &'a str,
    address: &'a str,
    certificate: &'a str,
    crl_sha256: &'a str,
    #[serde(deserialize_with = "secret_text")]
    roots: Zeroizing<String>,
    #[serde(deserialize_with = "secret_text")]
    crls: Zeroizing<String>,
}
impl ProfileRequest<'_> {
    fn profile(self) -> Result<ServerProfile, &'static str> {
        ServerProfile::new(
            self.id,
            self.origin,
            self.address.parse().map_err(|_| "server_address_invalid")?,
            self.certificate,
            self.crl_sha256,
            &self.roots,
            &self.crls,
        )
    }
}
fn secret_text<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}
fn optional_secret<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Zeroizing<String>>, D::Error> {
    secret_text(deserializer).map(Some)
}
fn text(value: &OsString) -> Result<&str, &'static str> {
    value.to_str().ok_or("server_arguments_invalid")
}

fn selected_public_profile(
    profile: &str,
    requested: &str,
    expected: &str,
) -> Result<ServerProfile, &'static str> {
    let server = ServerProfile::parse_public(profile.as_bytes())?;
    if expected != requested || server.connection_reference()["connectionSha256"] != expected {
        return Err("server_origin_mismatch");
    }
    Ok(server)
}
fn input_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::TimedOut => "server_deadline_exceeded",
        _ => "server_channel_failed",
    }
}
fn deliver(
    channel: &mut LocalChannel<'_>,
    cipher: &LocalCipher,
    tag: u8,
    value: &impl serde::Serialize,
) -> Result<(), &'static str> {
    let json = Zeroizing::new(serde_json::to_vec(value).map_err(|_| "server_result_invalid")?);
    deliver_bytes(channel, cipher, tag, json)
}
fn deliver_bytes(
    channel: &mut LocalChannel<'_>,
    cipher: &LocalCipher,
    tag: u8,
    payload: Zeroizing<Vec<u8>>,
) -> Result<(), &'static str> {
    let body = cipher.seal(tag, payload)?;
    channel
        .write_all(&[tag])
        .and_then(|()| channel.write_all(&(body.len() as u32).to_be_bytes()))
        .and_then(|()| channel.write_all(&body))
        .and_then(|()| channel.flush())
        .map_err(input_error)
}
// One shape check for every confidential local command. Typed structs alone
// also accept positional arrays in serde, which are not part of this protocol.
fn parse_request<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, &'static str> {
    serde_json::from_slice::<ekdys_core::JsonObject<T>>(bytes)
        .map(|ekdys_core::JsonObject(value)| value)
        .map_err(|_| "server_request_invalid")
}
fn request(
    channel: &mut LocalChannel<'_>,
    cipher: &LocalCipher,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut length = [0; 4];
    channel.read_exact(&mut length).map_err(input_error)?;
    request_body(channel, cipher, length)
}
fn request_body(
    channel: &mut LocalChannel<'_>,
    cipher: &LocalCipher,
    length: [u8; 4],
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let length = u32::from_be_bytes(length) as usize;
    if length <= 48 || length > MAX_MESSAGE_BYTES + 48 {
        return Err("server_channel_invalid");
    }
    let mut envelope = vec![0; length];
    channel.read_exact(&mut envelope).map_err(input_error)?;
    cipher.open(0, &envelope)
}
pub(super) fn run(args: &[OsString]) -> Result<(), &'static str> {
    if args.first().is_some_and(|arg| arg == "terminal") {
        return console::run(&args[1..]);
    }
    if args.len() == 1 && args[0] == "--help" {
        return write_stdout(format_args!("{USAGE}"));
    }
    if let [operation, digest, options @ ..] = args
        && (options.is_empty()
            || (operation == "connect-public-account"
                && matches!(options, [flag] if flag == "--protected-approvals")))
        && matches!(
            operation.to_str(),
            Some("connect-public-account" | "manage-public" | "register-public")
        )
    {
        let expected = text(digest)?;
        let input = io::stdin();
        let mut channel = LocalChannel::new(input.as_fd())?;
        let cipher = LocalCipher::new(RegistryKey::new(read_root(&mut channel)?)?, expected)?;
        return match operation.to_str() {
            Some("manage-public") => management::run_public(expected, &cipher, &mut channel),
            Some("register-public") => email::run_public(expected, &cipher, &mut channel),
            _ => login::run_public(!options.is_empty(), expected, &cipher, &mut channel),
        };
    }
    if let [operation, profile] = args
        && matches!(
            operation.to_str(),
            Some("check-connection" | "inspect-connection")
        )
    {
        return public_connection(text(profile)?, operation == "check-connection");
    }
    let [operation, path, profile, rest @ ..] = args else {
        return Err("server_arguments_invalid");
    };
    let operation = text(operation)?;
    let expected = match (operation, rest) {
        ("init", []) => None,
        (
            "change" | "show" | "show-default" | "probe" | "login" | "login-password"
            | "connect-account" | "devices" | "rotate-password" | "preview-media" | "email"
            | "manage" | "plugin-route",
            [expected],
        ) if parse_hex::<32>(text(expected)?).is_some() => Some(text(expected)?),
        _ => return Err("server_arguments_invalid"),
    };
    if parse_hex::<32>(text(profile)?).is_none_or(|v| v == [0; 32]) {
        return Err("server_arguments_invalid");
    }
    let input = io::stdin();
    let mut channel = LocalChannel::new(input.as_fd())?;
    let root = read_root(&mut channel)?;
    let cipher = LocalCipher::new(RegistryKey::new(root.clone())?, text(profile)?)?;
    let key = RegistryKey::new(root)?;
    if operation == "manage" {
        return management::run(
            Path::new(path),
            text(profile)?,
            expected.ok_or("server_arguments_invalid")?,
            key,
            &cipher,
            &mut channel,
        );
    }
    if operation == "email" {
        return email::run(
            Path::new(path),
            text(profile)?,
            expected.ok_or("server_arguments_invalid")?,
            key,
            &cipher,
            &mut channel,
        );
    }
    if operation == "preview-media" {
        return media::run(
            Path::new(path),
            text(profile)?,
            expected.ok_or("server_arguments_invalid")?,
            key,
            &cipher,
            &mut channel,
        );
    }
    if operation == "rotate-password" {
        return rotation::run(
            Path::new(path),
            text(profile)?,
            expected.ok_or("server_arguments_invalid")?,
            key,
            &cipher,
            &mut channel,
        );
    }
    if operation == "devices" {
        return devices::run(
            Path::new(path),
            text(profile)?,
            expected.ok_or("server_arguments_invalid")?,
            key,
            &cipher,
            &mut channel,
        );
    }
    if matches!(operation, "login" | "login-password" | "connect-account") {
        return login::run(
            operation,
            Path::new(path),
            text(profile)?,
            expected.ok_or("server_arguments_invalid")?,
            key,
            &cipher,
            &mut channel,
        );
    }
    let payload = if matches!(operation, "change" | "probe" | "plugin-route") {
        Some(request(&mut channel, &cipher)?)
    } else {
        None
    };
    let request = payload
        .as_ref()
        .map(|p| parse_request::<Request<'_>>(p))
        .transpose()?;
    if (operation == "probe") != matches!(request, Some(Request::Probe { .. }))
        || (operation == "plugin-route") != matches!(request, Some(Request::PluginRoute { .. }))
    {
        return Err("server_request_invalid");
    }
    let idle = channel.idle_observer();
    let cancelled = || !idle();
    let deadline = channel.deadline;
    let initial = Control::new(deadline, &cancelled);
    let mut registry = match expected {
        Some(expected) => Registry::open(Path::new(path), text(profile)?, expected, key, &initial)?,
        None => Registry::initialize(Path::new(path), text(profile)?, key, &initial)?,
    };
    let result = (|| {
        if operation == "show-default" {
            return Ok((registry.default_connection(&initial)?, false));
        }
        if operation == "show" || operation == "probe" {
            let result = if let Some(Request::Probe { package, instance }) = request {
                let package = Package::read(Path::new(package))?;
                registry.probe(&package, instance, &initial)?
            } else {
                registry.details(&initial)?
            };
            initial.check()?;
            return Ok((result, false));
        }
        let package = match &request {
            Some(Request::Bind { package, .. } | Request::PluginRoute { package, .. }) => {
                Some(Package::read(Path::new(package))?)
            }
            _ => None,
        };
        let change = match request {
            None => None,
            Some(Request::Add(profile)) => Some(Change::Add(profile.profile()?)),
            Some(Request::Replace(profile)) => Some(Change::Replace(profile.profile()?)),
            Some(Request::Default { server }) => Some(Change::Default(server)),
            Some(Request::Bind {
                instance, server, ..
            }) => Some(Change::Bind {
                package: package.as_ref().expect("loaded binding"),
                instance,
                destination: server,
            }),
            Some(Request::Unbind { instance }) => Some(Change::Unbind(instance)),
            Some(Request::Remove { server }) => Some(Change::Remove(server)),
            Some(Request::PluginRoute { sha256, server, .. }) => {
                let package = package.as_ref().expect("loaded binding");
                package.require_sha256(sha256)?;
                let routes = registry.plugin_route(package, server, &initial)?;
                let Some(server) = server else {
                    return Ok((routes, false));
                };
                Some(Change::Bind {
                    package,
                    instance: &package.manifest().id,
                    destination: server,
                })
            }
            _ => return Err("server_request_invalid"),
        };
        let prepared = registry.prepare(change, &initial)?;
        let plugin_route = operation == "plugin-route";
        let candidate = if plugin_route {
            serde_json::json!({"sha256": prepared.digest()})
        } else {
            prepared.details()
        };
        deliver(&mut channel, &cipher, 1, &candidate)?;
        let mut confirmed = [0; 32];
        channel.read_exact(&mut confirmed).map_err(input_error)?;
        let result = prepared.commit(&encode_hex(&confirmed), &initial)?;
        let receipt = if plugin_route {
            serde_json::json!({"sha256": result["sha256"]})
        } else {
            result
        };
        Ok((receipt, true))
    })();
    let closed = registry.close();
    let (value, committed) = match (result, closed) {
        (Err(error), Ok(())) => return Err(error),
        (Ok((_, true)), Err(_)) => return Err("server_registry_unknown_cleanup_failed"),
        (Err(error), Err(_)) if error.contains("unknown") => {
            return Err("server_registry_unknown_cleanup_failed");
        }
        (_, Err(_)) => return Err("server_registry_cleanup_failed"),
        (Ok(value), Ok(())) => value,
    };
    initial
        .check()
        .and_then(|()| deliver(&mut channel, &cipher, 2, &value))
        .map_err(|error| {
            if committed {
                "server_registry_unknown"
            } else {
                error
            }
        })
}

fn read_root(channel: &mut LocalChannel<'_>) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let mut root = Zeroizing::new([0; 32]);
    channel.read_exact(root.as_mut()).map_err(input_error)?;
    Ok(root)
}

fn public_connection(profile: &str, check_network: bool) -> Result<(), &'static str> {
    if parse_hex::<32>(profile).is_none_or(|value| value == [0; 32]) {
        return Err("server_arguments_invalid");
    }
    let input = io::stdin();
    let mut channel = LocalChannel::new(input.as_fd())?;
    let cipher = LocalCipher::new(RegistryKey::new(read_root(&mut channel)?)?, profile)?;
    let input = request(&mut channel, &cipher)?;
    let selection = ServerProfile::parse_public(&input)?;
    drop(input);
    let idle = channel.idle_observer();
    let cancelled = || !idle();
    let control = Control::new(channel.deadline, &cancelled);
    if check_network {
        selection.check_connection(&control)?;
    }
    control.check()?;
    deliver(
        &mut channel,
        &cipher,
        2,
        &serde_json::json!({"origin": selection.origin()}),
    )
}
