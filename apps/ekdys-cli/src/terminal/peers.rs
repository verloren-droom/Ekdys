//! One local approval, a single peer exchange, and private result delivery.
mod events;
mod file;
mod records;
use ekdys_cli::host::{
    peers::{MAX_PLUGIN_PEER_BYTES, Mode, Selection},
    plugins::{ClientPlugins, PeerCall},
};
use ekdys_cli::peers::{
    self, Control, Listener, MAX_CHAIN_BYTES, MAX_KEY_BYTES, MAX_PAYLOAD_BYTES,
    MAX_REVOCATION_BYTES, MAX_ROOTS_BYTES, Pairing, Reference, Revocations,
};
use ekdys_core::{Consent, encoding::encode_hex};
use ekdys_executor::{ExecutionReport, local_channel::LocalChannel};
use ekdys_package::Package;
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    net::SocketAddrV4,
    os::fd::AsFd,
    path::Path,
};
use zeroize::Zeroizing;

const USAGE: &str = "ekdys-cli p2p connect IPV4:PORT SERVER_NAME PEER_CERT_SHA256 CRL_SHA256 SCOPE\n\
ekdys-cli p2p listen IPV4:PORT PEER_CERT_SHA256 CRL_SHA256 SCOPE\n\
ekdys-cli p2p plugin PACKAGE_DIR connect IPV4:PORT SERVER_NAME PEER_CERT_SHA256 CRL_SHA256 SCOPE\n\
ekdys-cli p2p plugin PACKAGE_DIR listen IPV4:PORT PEER_CERT_SHA256 CRL_SHA256 SCOPE\n\
async SDK: replace plugin with sdk; payload is bounded PeerRequest JSON; separate verified stdin/stdout sockets\n\
isolated async plugin: replace plugin with worker; same private input, approval and result framing\n\
online account: p2p account-worker PACKAGE_DIR AUTH_IPV4:PORT AUTH_NAME AUTH_CERT_SHA256 INSTANCE DEPLOYMENT USER DEVICE_GENERATION DEVICE_PUBLIC_KEY CERT_REVISION connect|listen ...\n\
account input: device certificate signature64, then original TLS/input fields; current authority is independently selected\n\
bulk transfer: p2p file (send|forward) IPV4:PORT TLS_NAME PEER_CERT_SHA256 | p2p file (receive|resume-receive|repair-receive) IPV4:PORT PEER_CERT_SHA256 [--compress] [--progress]\n\
pairing: p2p pair RECORD PROFILE PEER_CERT_SHA256 CRL_SHA256 SCOPE SERVER_NAME\n\
pairing update: p2p update RECORD PROFILE CURRENT_SHA256 PEER_CERT_SHA256 CRL_SHA256 SCOPE SERVER_NAME\n\
device pairing: p2p pair-device RECORD PROFILE DEVICE_PUBLIC_KEY CERT_REVISION PEER_CERT_SHA256 CRL_SHA256 SCOPE SERVER_NAME\n\
device update: p2p update-device RECORD PROFILE CURRENT_SHA256 DEVICE_PUBLIC_KEY CERT_REVISION PEER_CERT_SHA256 CRL_SHA256 SCOPE SERVER_NAME\n\
device input: record root32, device signature64, then original four lengths and TLS material\n\
pairing revocation: p2p revoke RECORD PROFILE CURRENT_SHA256\n\
paired plugin: p2p paired PACKAGE_DIR connect|listen IPV4:PORT RECORD PROFILE CURRENT_SHA256\n\
paired async SDK: replace paired with paired-sdk; payload is PeerRequest JSON\n\
plugin approval: 4+metadata_len(u32be)+metadata_json+challenge32; verify actual body hash before echo\n\
plugin result: 5+json_len(u32be)+peer_result_json; client plugin body limit 16384\n\
stdin: verified same-UID anonymous AF_UNIX stream socketpair, fixed 15s total\n\
input: roots_len,crls_len,chain_len,key_len,payload_len (u32be), then bounded PEM roots/crls/chain/key and payload\n\
approval: receive 1+challenge32, independently confirm peer and payload, echo challenge32\n\
ready: receive 2+ipv4(4)+port(u16be); result: 3+length(u32be)+payload\n\
keep the controller write side open and idle; any extra byte or EOF cancels\n\
no key/payload files, argv, env or public output; no account login or plugin grants\n";

pub(super) fn run(args: &[OsString]) -> Result<(), &'static str> {
    fn text(value: &OsString) -> Result<&str, &'static str> {
        value.to_str().ok_or("peer_arguments_invalid")
    }
    if matches!(args, [help] if help == "--help") {
        return super::write_stdout(format_args!("{USAGE}"));
    }
    if args.first().is_some_and(|value| value == "file") {
        return file::run(args);
    }
    if matches!(args.first(),Some(value) if value=="events") {
        return events::run(args);
    }
    if matches!(args.first(), Some(value) if value == "pair" || value == "update" || value == "pair-device" || value == "update-device" || value == "revoke" || value == "paired" || value == "paired-sdk")
    {
        return records::run(args);
    }
    struct Account<'a> {
        address: SocketAddrV4,
        name: &'a str,
        pin: &'a str,
        selection: peers::account::DeviceSelection,
        key: &'a str,
        certificate_revision: &'a str,
    }
    let (plugin_path, sdk, interactive, account, args) = match args {
        [
            first,
            path,
            address,
            name,
            pin,
            instance,
            deployment,
            user,
            generation,
            key,
            revision,
            rest @ ..,
        ] if first == "account-worker" => {
            let address = text(address)?.parse().map_err(|_| "peer_address_invalid")?;
            peers::validate_address(address, false)?;
            rustls::pki_types::ServerName::try_from(text(name)?)
                .map_err(|_| "peer_name_invalid")?;
            let selection = peers::account::DeviceSelection::new(
                text(instance)?,
                text(deployment)?,
                text(user)?,
                text(generation)?,
                text(key)?,
            )?;
            peers::device::DeviceBinding::validate_reference(text(key)?, text(revision)?)?;
            if ekdys_core::encoding::parse_hex::<32>(text(pin)?).is_none() {
                return Err("peer_reference_invalid");
            }
            (
                Some(Path::new(path)),
                false,
                true,
                Some(Account {
                    address,
                    name: text(name)?,
                    pin: text(pin)?,
                    selection,
                    key: text(key)?,
                    certificate_revision: text(revision)?,
                }),
                rest,
            )
        }
        [first, path, rest @ ..] if first == "plugin" || first == "sdk" || first == "worker" => (
            Some(Path::new(path)),
            first == "sdk",
            first == "worker",
            None,
            rest,
        ),
        _ => (None, false, false, None, args),
    };
    let (listening, address, name, expected, crl_expected, scope) = match args {
        [mode, address, name, expected, crls, scope] if mode == "connect" => {
            rustls::pki_types::ServerName::try_from(text(name)?)
                .map_err(|_| "peer_name_invalid")?;
            (false, address, text(name)?, expected, crls, scope)
        }
        [mode, address, expected, crls, scope] if mode == "listen" => {
            (true, address, "", expected, crls, scope)
        }
        _ => return Err(USAGE),
    };
    let address: SocketAddrV4 = text(address)?.parse().map_err(|_| "peer_address_invalid")?;
    peers::validate_address(address, listening)?;
    let reference = Reference::new(text(expected)?, text(scope)?)?;
    let crl_expected = text(crl_expected)?;
    if ekdys_core::encoding::parse_hex::<32>(crl_expected).is_none() {
        return Err("peer_revocation_reference_invalid");
    }
    let plugin = plugin_path.map(load_plugin).transpose()?;
    let input = io::stdin();
    let output = io::stdout();
    let mut channel = if sdk {
        LocalChannel::with_output(input.as_fd(), output.as_fd())
    } else {
        LocalChannel::new(input.as_fd())
    }
    .map_err(|_| "peer_channel_required")?;
    let device = if let Some(account) = &account {
        let mut proof = [0; 64];
        channel.read_exact(&mut proof).map_err(input_error)?;
        Some(peers::device::DeviceBinding::new(
            account.key,
            account.certificate_revision,
            text(expected)?,
            &proof,
        )?)
    } else {
        None
    };
    let mut header = [0; 20];
    channel.read_exact(&mut header).map_err(input_error)?;
    let lengths: [usize; 5] = std::array::from_fn(|i| {
        u32::from_be_bytes(
            header[4 * i..4 * i + 4]
                .try_into()
                .expect("four header bytes"),
        ) as usize
    });
    for (i, max) in [
        MAX_ROOTS_BYTES,
        MAX_REVOCATION_BYTES,
        MAX_CHAIN_BYTES,
        MAX_KEY_BYTES,
        if sdk {
            ekdys_core::MAX_JSON_BYTES
        } else if plugin.is_some() {
            MAX_PLUGIN_PEER_BYTES
        } else {
            MAX_PAYLOAD_BYTES
        },
    ]
    .into_iter()
    .enumerate()
    {
        if lengths[i] > max || i < 4 && lengths[i] == 0 {
            return Err("peer_material_invalid");
        }
    }
    fn read_field(
        channel: &mut LocalChannel<'_>,
        length: usize,
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let mut bytes = Zeroizing::new(vec![0; length]);
        channel.read_exact(&mut bytes).map_err(input_error)?;
        Ok(bytes)
    }
    let roots = read_field(&mut channel, lengths[0])?;
    let crls = read_field(&mut channel, lengths[1])?;
    let revocations = Revocations::new(crl_expected, &crls)?;
    drop(crls);
    let chain = read_field(&mut channel, lengths[2])?;
    let key = read_field(&mut channel, lengths[3])?;
    let payload = read_field(&mut channel, lengths[4])?;
    let pairing = Pairing::new(reference, &roots, &chain, key, revocations)?;
    let authority = account
        .map(|account| {
            peers::account::AuthorityClient::new(
                &pairing,
                account.address,
                account.name,
                account.pin,
                account.selection,
            )
        })
        .transpose()?;
    // Material is consumed before approving or creating any network resource.
    drop((roots, chain));
    if let Some(plugin) = plugin {
        let mut selection = if listening {
            Selection::listen(pairing, address)?
        } else {
            Selection::connect(pairing, address, name)?
        };
        if let (Some(device), Some(authority)) = (device, authority) {
            selection = selection.account_device(device, authority)?;
        }
        return plugin_exchange(
            &mut channel,
            plugin,
            selection,
            text(expected)?,
            text(scope)?,
            payload,
            if sdk {
                Execution::BoundSdk
            } else if interactive {
                Execution::InteractiveWorker
            } else {
                Execution::RequestWorker
            },
        );
    }
    approve(&mut channel, None)?;
    let listener = if listening {
        let cancelled = || !channel.peer_is_idle();
        let control = Control::new(channel.started, &cancelled);
        Some(Listener::bind(address, &control)?)
    } else {
        None
    };
    let selected = match &listener {
        Some(listener) => listener.local_addr()?,
        None => address,
    };
    ready(&mut channel, selected)?;
    let body = {
        let cancelled = || !channel.peer_is_idle();
        let control = Control::new(channel.started, &cancelled);
        match listener {
            Some(listener) => listener.exchange(pairing, &payload, &control)?,
            None => pairing.connect(address, name, &payload, &control)?,
        }
    };
    deliver(&mut channel, 3, &body)
}

fn load_plugin(path: &Path) -> Result<(ClientPlugins, String, String), &'static str> {
    let package = Package::read(path)?;
    let id = package.manifest().id.clone();
    let hash = encode_hex(package.sha256());
    let mut plugins = ClientPlugins::new()?;
    plugins.install(package)?;
    plugins.enable(&id)?;
    Ok((plugins, id, hash))
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Execution {
    RequestWorker,
    InteractiveWorker,
    BoundSdk,
}
fn plugin_exchange(
    channel: &mut LocalChannel<'_>,
    (mut plugins, id, package_hash): (ClientPlugins, String, String),
    selection: Selection,
    peer: &str,
    scope: &str,
    payload: Zeroizing<Vec<u8>>,
    execution: Execution,
) -> Result<(), &'static str> {
    let idle = channel.idle_observer();
    let cancelled = || !idle();
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Input<'a> {
        peer_version: u8,
        mode: Mode,
        peer_sha256: &'a str,
        scope: &'a str,
        payload_hex: &'a str,
    }
    let request = if execution == Execution::BoundSdk {
        payload
    } else {
        let encoded = Zeroizing::new(encode_hex(&payload));
        let request = Zeroizing::new(
            serde_json::to_vec(&Input {
                peer_version: 1,
                mode: selection.mode(),
                peer_sha256: peer,
                scope,
                payload_hex: &encoded,
            })
            .map_err(|_| "peer_request_invalid")?,
        );
        drop(payload);
        request
    };
    let call = PeerCall {
        plugin: &id,
        selection,
        input: std::str::from_utf8(&request).map_err(|_| "peer_request_invalid")?,
        started: channel.started,
        cancelled: &cancelled,
    };
    if execution == Execution::InteractiveWorker {
        let shared = std::cell::RefCell::new(&mut *channel);
        let mut report = ExecutionReport::default();
        let result = plugins.exchange_peer(
            call,
            super::execution::worker_command()?,
            &mut report,
            |details| {
                let description = describe(details, &package_hash)?;
                approve(&mut shared.borrow_mut(), Some((4, &description)))?;
                Ok(Consent::Allow)
            },
            |selected| ready(&mut shared.borrow_mut(), selected),
        );
        if result.is_err() {
            // Failure output cannot report its own write failure. Keep the
            // original operation status and never use the private result pipe.
            let _ = super::execution::write_interaction_failure(io::stderr().lock(), &report);
        }
        let result = result?;
        return deliver(channel, 5, result.as_bytes());
    }
    let pending = if execution == Execution::BoundSdk {
        plugins.bind_peer(call)?
    } else {
        plugins.request_peer(
            call,
            super::execution::worker_command()?,
            &mut ExecutionReport::default(),
        )?
    };
    drop(request);
    let details = pending.details(plugins.host())?;
    let description = describe(&details, &package_hash)?;
    approve(channel, Some((4, &description)))?;
    let approved = plugins.decide(pending, Consent::Allow)?;
    let result = approved.exchange(plugins.host(), |selected| ready(channel, selected))?;
    deliver(channel, 5, result.as_bytes())
}
fn describe(
    details: &ekdys_cli::host::peers::Details<'_>,
    package_hash: &str,
) -> Result<String, &'static str> {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Description<'a> {
        plugin: &'a str,
        package_sha256: &'a str,
        crl_sha256: String,
        address: SocketAddrV4,
        server_name: Option<&'a str>,
        device: Option<&'a peers::device::DeviceDetails>,
        account: Option<serde_json::Value>,
        purpose: &'a str,
        mode: Mode,
        peer_sha256: &'a str,
        scope: &'a str,
        bytes: usize,
        payload_sha256: String,
    }
    serde_json::to_string(&Description {
        plugin: details.plugin,
        package_sha256: package_hash,
        crl_sha256: encode_hex(details.crl_sha256),
        address: details.address,
        server_name: details.server_name,
        device: details.device.as_ref(),
        account: details.account.map(|authority| {
            let selected=authority.selection();
            let (address,name,pin)=authority.endpoint();
            serde_json::json!({"address":address,"serverName":name,"certificateSha256":encode_hex(pin),
                "instance":encode_hex(&selected.instance),"deployment":encode_hex(&selected.deployment),
                "user":format!("user:{}",encode_hex(&selected.user)),"deviceGeneration":selected.generation.to_string()})
        }),
        purpose: details.purpose,
        mode: details.mode,
        peer_sha256: details.peer_sha256,
        scope: details.scope,
        bytes: details.bytes,
        payload_sha256: encode_hex(&details.payload_sha256),
    })
    .map_err(|_| "peer_request_invalid")
}
fn approve(
    channel: &mut LocalChannel<'_>,
    description: Option<(u8, &str)>,
) -> Result<(), &'static str> {
    let mut challenge = [0; 32];
    SystemRandom::new()
        .fill(&mut challenge)
        .map_err(|_| "peer_random_failed")?;
    if let Some((tag, description)) = description {
        if description.len() > 4096 {
            return Err("peer_request_invalid");
        }
        channel
            .write_all(&[tag])
            .and_then(|()| channel.write_all(&(description.len() as u32).to_be_bytes()))
            .and_then(|()| channel.write_all(description.as_bytes()))
            .map_err(input_error)?;
    } else {
        channel.write_all(&[1]).map_err(input_error)?;
    }
    channel.write_all(&challenge).map_err(input_error)?;
    let mut approval = [0; 32];
    channel.read_exact(&mut approval).map_err(input_error)?;
    if approval != challenge {
        return Err("peer_approval_rejected");
    }
    if !channel.peer_is_idle() {
        return Err("peer_cancelled");
    }
    Ok(())
}
fn ready(channel: &mut LocalChannel<'_>, selected: SocketAddrV4) -> Result<(), &'static str> {
    let mut ready = [0; 7];
    ready[0] = 2;
    ready[1..5].copy_from_slice(&selected.ip().octets());
    ready[5..].copy_from_slice(&selected.port().to_be_bytes());
    channel.write_all(&ready).map_err(input_error)
}
fn deliver(channel: &mut LocalChannel<'_>, tag: u8, body: &[u8]) -> Result<(), &'static str> {
    if !channel.peer_is_idle() {
        return Err("peer_exchange_unknown");
    }
    channel
        .write_all(&[tag])
        .and_then(|()| channel.write_all(&(body.len() as u32).to_be_bytes()))
        .and_then(|()| channel.write_all(body))
        .and_then(|()| channel.flush())
        .map_err(|_| "peer_exchange_unknown")?;
    if !channel.peer_is_idle() {
        return Err("peer_exchange_unknown");
    }
    Ok(())
}

fn input_error(error: io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::TimedOut {
        "peer_deadline_exceeded"
    } else {
        "peer_channel_io"
    }
}
