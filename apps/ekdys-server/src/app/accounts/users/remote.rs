//! One explicitly admitted remote account; supervisor retains the local socket.
use super::*;
use ekdys_core::encoding::parse_hex;
use ekdys_peer::{
    Control, Listener,
    account::{live, session::SCOPE},
};
use ekdys_server::accounts::users::PluginSessionPolicy;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClientCertificate {
    Required,
    Approved,
    Disabled,
}

pub(super) fn serve(args: &[OsString]) -> Result<(), &'static str> {
    let [mode, path, deployment, hash, id, extra @ ..] = args else {
        return Err("account_input_invalid");
    };
    let (extra, announcements) = match extra {
        [options @ .., flag, target]
            if flag == "--announcements" && mode == "--serve-user-session" =>
        {
            (options, Some(Path::new(target)))
        }
        _ => (extra, None),
    };
    let (reconnect, extra) = match (mode.to_str(), extra) {
        (Some("--serve-user-session"), [password, option])
            if password == "--password-only" && option == "--reconnect" =>
        {
            (true, &extra[..1])
        }
        _ => (false, extra),
    };
    let device = match (mode.to_str(), extra) {
        (Some("--serve-user" | "--serve-user-session"), []) => None,
        (Some("--serve-user-session"), [argument])
            if argument == "--plugin-sessions" || argument == "--approved-client" =>
        {
            None
        }
        (Some("--serve-user-session"), [first, second])
            if first == "--approved-client" && second == "--plugin-sessions" =>
        {
            None
        }
        (Some("--serve-user" | "--serve-user-session"), [argument])
            if argument == "--password-only" =>
        {
            None
        }
        (Some("--serve-user-devices"), []) => None,
        (Some("--serve-user-password"), []) => None,
        (Some("--serve-device"), [generation, public]) => {
            let value = text(generation)?;
            let generation = value.parse::<u64>().map_err(|_| "user_device_unknown")?;
            if generation == 0
                || generation.to_string() != value
                || parse_hex::<32>(text(public)?).is_none_or(|v| v == [0; 32])
            {
                return Err("user_device_unknown");
            }
            Some((generation, text(public)?))
        }
        _ => return Err("account_input_invalid"),
    };
    let plugins = extra.iter().any(|argument| argument == "--plugin-sessions");
    let certificate = if extra.iter().any(|argument| argument == "--password-only") {
        ClientCertificate::Disabled
    } else if extra.iter().any(|argument| argument == "--approved-client") {
        ClientCertificate::Approved
    } else {
        ClientCertificate::Required
    };
    let id = text(id)?;
    let input = io::stdin();
    let mut channel = Channel::new(input.as_fd())?;
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(channel.deadline, &cancelled);
    let mut root = Zeroizing::new([0; 32]);
    channel.read_exact(&mut *root).map_err(input_error)?;
    let mut owner = UserDirectory::open(
        Path::new(path),
        text(deployment)?,
        text(hash)?,
        UserDirectoryKey::new(root)?,
        &control,
    )?;
    let result = (|| {
        current::bind(&mut owner, &mut channel, &control)?;
        if let Some(path) = announcements {
            let key = super::super::announcement_key(&mut channel)?;
            owner.open_announcements(path, key)?;
        }
        run(
            &mut owner,
            &mut channel,
            id,
            device,
            (text(mode)?, plugins, certificate, reconnect),
            &control,
            input.as_fd(),
        )
    })();
    close(owner, result)
}
fn run(
    owner: &mut UserDirectory,
    channel: &mut Channel<'_>,
    id: &str,
    device: Option<(u64, &str)>,
    (mode, plugin_sessions, certificate, reconnect): (&str, bool, ClientCertificate, bool),
    control: &MailControl<'_>,
    supervisor: std::os::fd::BorrowedFd<'_>,
) -> Result<(), &'static str> {
    let user = owner.select_user(id, control)?;
    let selection = device
        .map(|(generation, public)| owner.select_device(id, generation, public, control))
        .transpose()?;
    let mut header = [0; 38];
    channel.read_exact(&mut header).map_err(input_error)?;
    let address = std::net::SocketAddrV4::new(
        std::net::Ipv4Addr::new(header[0], header[1], header[2], header[3]),
        u16::from_be_bytes([header[4], header[5]]),
    );
    ekdys_peer::validate_address(address, true)?;
    if (mode == "--serve-user-session" || certificate == ClientCertificate::Disabled)
        && !address.ip().is_loopback()
        && !address.ip().is_private()
    {
        return Err("peer_address_invalid");
    }
    if certificate == ClientCertificate::Disabled {
        if header[6..] != [0; 32] {
            return Err("peer_material_invalid");
        }
        let transport = ekdys_peer::PasswordServer::read_local(channel)?;
        let idle = channel.idle_observer();
        let stopped = || !idle();
        let lifetime =
            (mode == "--serve-user-session").then(|| live::Lifetime::new(channel.started));
        let (network, deadline) = if let Some(lifetime) = &lifetime {
            (
                Control::for_live(lifetime, &stopped).with_idle_wakeup(supervisor),
                lifetime.end(),
            )
        } else {
            (
                Control::new(channel.started, &stopped).with_deadline(channel.deadline),
                channel.deadline,
            )
        };
        let cancelled = AtomicBool::new(false);
        let session_control = MailControl::new(deadline, &cancelled).with_cancelled(&stopped);
        let listener = listen(owner, channel, address, &network)?;
        for _ in 0..64 {
            if reconnect && stopped() {
                return Ok(());
            }
            let next = lifetime.as_ref().map(|_| {
                let lifetime = live::Lifetime::new(Instant::now());
                lifetime.cap(deadline);
                if reconnect {
                    lifetime.wait();
                }
                lifetime
            });
            let step_network = next
                .as_ref()
                .map(|step| Control::for_live(step, &stopped).with_idle_wakeup(supervisor));
            let outcome = owner.serve_password_without_client_certificate(
                &listener,
                transport.clone(),
                &user,
                step_network.as_ref().unwrap_or(&network),
                &session_control,
            );
            match outcome {
                Ok(true) => {}
                Ok(false) if !reconnect => return Ok(()),
                Ok(false) => {}
                Err("peer_deadline_exceeded") if reconnect && Instant::now() >= deadline => {
                    return Ok(());
                }
                Err(
                    "peer_cancelled"
                    | "current_unavailable"
                    | "user_directory_cancelled_or_expired",
                ) if reconnect && stopped() => return Ok(()),
                Err(
                    "account_unauthorized"
                    | "peer_transport_failed"
                    | "peer_conversation_unknown"
                    | "peer_deadline_exceeded",
                ) if reconnect && Instant::now() < deadline && !stopped() => {}
                Err(error) => return Err(error),
            }
        }
        return Ok(());
    }
    let scope = if mode == "--serve-user-password" {
        ekdys_peer::account::rotation::SCOPE
    } else if mode == "--serve-user-devices" {
        ekdys_peer::account::devices::SCOPE
    } else if mode == "--serve-user-session" {
        live::SCOPE
    } else if device.is_some() {
        SCOPE
    } else {
        ekdys_peer::account::password::SCOPE
    };
    let pairing = read_pairing(channel, &header[6..], scope)?;
    let plugins = if plugin_sessions {
        PluginSessionPolicy::read(channel)?
    } else {
        PluginSessionPolicy::default()
    };
    let idle = channel.idle_observer();
    let stopped = || !idle();
    if mode == "--serve-user-session" {
        let lifetime = live::Lifetime::new(channel.started);
        let network = Control::for_live(&lifetime, &stopped).with_idle_wakeup(supervisor);
        let cancelled = AtomicBool::new(false);
        let session_control = MailControl::new(lifetime.end(), &cancelled).with_cancelled(&stopped);
        if certificate == ClientCertificate::Approved {
            owner.require_approved_client(&user.user, pairing.peer_sha256(), &session_control)?;
        }
        let listener = listen(owner, channel, address, &network)?;
        return if certificate == ClientCertificate::Approved {
            owner.serve_approved_password_connection(
                &listener,
                pairing,
                &user,
                &network,
                &session_control,
                &plugins,
            )
        } else {
            owner.serve_password_with_plugins(
                &listener,
                pairing,
                &user,
                &network,
                &session_control,
                &plugins,
            )
        };
    }
    let network = Control::new(channel.started, &stopped).with_deadline(channel.deadline);
    let listener = listen(owner, channel, address, &network)?;
    if mode == "--serve-user-password" {
        return owner.serve_password_rotation(&listener, pairing, &user, &network, control, |candidate, phase| {
            use ekdys_server::accounts::users::PasswordChangePhase;
            send(channel, &serde_json::json!({
                "state":match phase {PasswordChangePhase::Prepared=>"prepared",PasswordChangePhase::Committed=>"committed"},
                "recordHash":encode_hex(&candidate.hash),"revision":candidate.revision,"revokesAllDevices":true,
            }))
        });
    }
    if mode == "--serve-user-devices" {
        return owner.serve_device_management(&listener, pairing, &user, &network, control, |candidate, phase| {
            use ekdys_server::accounts::users::DeviceChangePhase;
            send(channel, &serde_json::json!({
                "state":match phase {DeviceChangePhase::Prepared=>"prepared",DeviceChangePhase::Committed=>"committed"},
                "recordHash":encode_hex(&candidate.hash), "revision":candidate.revision,
                "deviceGeneration":candidate.generation.to_string(), "operation":candidate.operation,
            }))
        });
    }
    match selection {
        Some(selection) => {
            owner.serve_device_session(&listener, pairing, &selection, &network, control)
        }
        None => owner.serve_password_session(&listener, pairing, &user, &network, control),
    }
}

fn listen(
    owner: &UserDirectory,
    channel: &mut Channel<'_>,
    address: std::net::SocketAddrV4,
    network: &Control<'_>,
) -> Result<Listener, &'static str> {
    let listener = Listener::bind(address, network)?.with_admission(owner.connection_admission()?);
    send(
        channel,
        &serde_json::json!({"address":listener.local_addr()?.to_string(),"instance":owner.authority_instance()?}),
    )?;
    Ok(listener)
}
