//! Private terminal assembly. Pairing storage/crypto and grants stay in owners.
use super::{
    Control, LocalChannel, MAX_PLUGIN_PEER_BYTES, Mode, approve, deliver, input_error, load_plugin,
    plugin_exchange,
};
use super::{
    Execution,
    material::{self, Material},
    text,
};
use ekdys_cli::{
    host::peers::record::{PairingRecord, RecordKey, RecordMaterial},
    peers,
};
use std::{ffi::OsString, io::Read, net::SocketAddrV4, path::Path};
use zeroize::Zeroizing;
fn key(channel: &mut LocalChannel<'_>) -> Result<RecordKey, &'static str> {
    let mut bytes = Zeroizing::new([0; 32]);
    channel.read_exact(bytes.as_mut()).map_err(input_error)?;
    RecordKey::new(bytes)
}
enum Command<'a> {
    Write {
        path: &'a Path,
        profile: &'a str,
        expected: Option<&'a str>,
        device: Option<(&'a str, &'a str)>,
        peer: &'a str,
        crl: &'a str,
        scope: &'a str,
        name: &'a str,
    },
    Revoke {
        path: &'a Path,
        profile: &'a str,
        expected: &'a str,
    },
    Exchange {
        sdk: bool,
        package: &'a Path,
        mode: Mode,
        address: SocketAddrV4,
        path: &'a Path,
        profile: &'a str,
        expected: &'a str,
    },
}
pub(super) fn run(args: &[OsString]) -> Result<(), &'static str> {
    let command = match args {
        [op, path, profile, rest @ ..]
            if op == "pair" || op == "update" || op == "pair-device" || op == "update-device" =>
        {
            let (expected, rest) = match rest {
                [expected, rest @ ..] if op == "update" || op == "update-device" => {
                    (Some(text(expected)?), rest)
                }
                rest if op == "pair" || op == "pair-device" => (None, rest),
                _ => return Err("peer_arguments_invalid"),
            };
            let (device, rest) = if op == "pair-device" || op == "update-device" {
                let [key, revision, rest @ ..] = rest else {
                    return Err("peer_arguments_invalid");
                };
                peers::device::DeviceBinding::validate_reference(text(key)?, text(revision)?)?;
                (Some((text(key)?, text(revision)?)), rest)
            } else {
                (None, rest)
            };
            let [peer, crl, scope, name] = rest else {
                return Err("peer_arguments_invalid");
            };
            peers::Reference::new(text(peer)?, text(scope)?)?;
            if ekdys_core::encoding::parse_hex::<32>(text(crl)?).is_none() {
                return Err("peer_revocation_reference_invalid");
            }
            rustls::pki_types::ServerName::try_from(text(name)?)
                .map_err(|_| "peer_name_invalid")?;
            Command::Write {
                path: Path::new(path),
                profile: text(profile)?,
                expected,
                device,
                peer: text(peer)?,
                crl: text(crl)?,
                scope: text(scope)?,
                name: text(name)?,
            }
        }
        [op, path, profile, expected] if op == "revoke" => Command::Revoke {
            path: Path::new(path),
            profile: text(profile)?,
            expected: text(expected)?,
        },
        [op, package, mode, address, path, profile, expected]
            if op == "paired" || op == "paired-sdk" =>
        {
            let mode = match text(mode)? {
                "connect" => Mode::Connect,
                "listen" => Mode::Listen,
                _ => return Err("peer_arguments_invalid"),
            };
            let address = text(address)?.parse().map_err(|_| "peer_address_invalid")?;
            peers::validate_address(address, mode == Mode::Listen)?;
            Command::Exchange {
                sdk: op == "paired-sdk",
                package: Path::new(package),
                mode,
                address,
                path: Path::new(path),
                profile: text(profile)?,
                expected: text(expected)?,
            }
        }
        _ => return Err("peer_arguments_invalid"),
    };
    let (profile, expected) = match &command {
        Command::Write {
            profile, expected, ..
        } => (*profile, *expected),
        Command::Revoke {
            profile, expected, ..
        }
        | Command::Exchange {
            profile, expected, ..
        } => (*profile, Some(*expected)),
    };
    if ekdys_core::encoding::parse_hex::<32>(profile).is_none_or(|v| v == [0; 32]) {
        return Err("peer_pairing_profile_invalid");
    }
    if expected.is_some_and(|s| ekdys_core::encoding::parse_hex::<32>(s).is_none()) {
        return Err("peer_pairing_hash_invalid");
    }
    let separate_output = matches!(&command, Command::Exchange { sdk: true, .. });
    super::with_channel(separate_output, |channel| execute(channel, command))
}

fn execute(channel: &mut LocalChannel<'_>, command: Command<'_>) -> Result<(), &'static str> {
    let key = key(channel)?;
    let idle = channel.idle_observer();
    let cancelled = || !idle();
    let control = Control::new(channel.started, &cancelled);
    let proposed = match command {
        Command::Write {
            path,
            profile,
            expected,
            device,
            peer,
            crl,
            scope,
            name,
        } => {
            let device = device
                .map(|(key, revision)| {
                    let mut proof = [0; 64];
                    channel.read_exact(&mut proof).map_err(input_error)?;
                    peers::device::DeviceBinding::new(key, revision, peer, &proof)
                })
                .transpose()?;
            let Material {
                roots,
                crls,
                chain,
                private_key,
            } = Material::read(channel)?;
            let material = RecordMaterial {
                device,
                peer_sha256: peer,
                crl_sha256: crl,
                scope,
                server_name: name,
                roots: &roots,
                crls: &crls,
                chain: &chain,
                private_key,
            };
            match expected {
                Some(expected) => PairingRecord::open(path, profile, expected, key, &control)?
                    .prepare_update(material, &control)?,
                None => PairingRecord::prepare(path, profile, key, material, &control)?,
            }
        }
        Command::Revoke {
            path,
            profile,
            expected,
        } => PairingRecord::open(path, profile, expected, key, &control)?
            .prepare_revocation(&control)?,
        Command::Exchange {
            sdk,
            package,
            mode,
            address,
            path,
            profile,
            expected,
        } => {
            let plugin = load_plugin(package)?;
            let mut header = [0; 4];
            channel.read_exact(&mut header).map_err(input_error)?;
            let length = u32::from_be_bytes(header) as usize;
            if length
                > if sdk {
                    ekdys_core::MAX_JSON_BYTES
                } else {
                    MAX_PLUGIN_PEER_BYTES
                }
            {
                return Err("peer_payload_too_large");
            }
            let payload = material::field(channel, length)?;
            let mut record = PairingRecord::open(path, profile, expected, key, &control)?;
            let details = record.details(&control)?;
            let (peer, scope) = (details.peer_sha256.to_owned(), details.scope.to_owned());
            let selection = record.select(mode, address, &control)?;
            let result = plugin_exchange(
                channel,
                plugin,
                selection,
                &peer,
                &scope,
                payload,
                if sdk {
                    Execution::BoundSdk
                } else {
                    Execution::RequestWorker
                },
            );
            let closed = record.close();
            return match (result, closed) {
                (_, Err(_)) => Err("peer_pairing_cleanup_failed"),
                (result, Ok(())) => result,
            };
        }
    };
    let description =
        serde_json::to_string(&proposed.details()).map_err(|_| "peer_pairing_invalid")?;
    let confirmation = proposed.details().record_sha256;
    approve(channel, Some((6, &description)))?;
    let record = proposed.commit(&confirmation, &control)?;
    let description = serde_json::to_string(
        &record
            .details(&control)
            .map_err(|_| "peer_pairing_unknown")?,
    )
    .map_err(|_| "peer_pairing_unknown")?;
    let result = deliver(channel, 7, description.as_bytes()).map_err(|_| "peer_pairing_unknown");
    let closed = record.close();
    match (result, closed) {
        (_, Err(_)) => Err("peer_pairing_unknown_cleanup_failed"),
        (result, Ok(())) => result,
    }
}
