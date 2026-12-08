//! Ordinary identity consumers on the existing verified local secret channel.
use super::{Channel, input_error, write_stdout};
use ekdys_core::encoding::encode_hex;
use ekdys_server::accounts::{
    mail::MailControl,
    users::{
        ClientCertificateStatus, PreparedDeviceChange, UserDirectory, UserDirectoryKey, UserSession,
    },
};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::fd::AsFd,
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
pub(in crate::app::accounts) mod current;
mod email;
mod management;
pub(in crate::app) mod plugin_application;
#[cfg(feature = "media")]
pub(in crate::app) mod plugin_media;
mod remote;
mod remote_email;
mod terminal;
pub(super) fn manage(args: &[OsString]) -> Result<(), &'static str> {
    management::command(args)
}
pub(super) fn terminal_command(args: &[OsString]) -> Result<(), &'static str> {
    terminal::command(args)
}
pub(super) fn serve_device(args: &[OsString]) -> Result<(), &'static str> {
    remote::serve(args)
}
pub(super) fn serve_email(args: &[OsString]) -> Result<(), &'static str> {
    remote_email::command(args)
}

pub(super) fn command(args: &[OsString]) -> Result<(), &'static str> {
    let [mode, path, deployment, hash, id, extra @ ..] = args else {
        return Err("account_input_invalid");
    };
    let device = match (mode.to_str(), extra) {
        (Some("--login-user"), []) => None,
        (Some("--login-device"), [generation, public]) => {
            let value = text(generation)?;
            let generation = value.parse::<u64>().map_err(|_| "user_device_unknown")?;
            if generation == 0 || generation.to_string() != value {
                return Err("user_device_unknown");
            }
            Some((generation, text(public)?))
        }
        _ => return Err("account_input_invalid"),
    };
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
        let session = if let Some((generation, public)) = device {
            let challenge = owner.prepare_device_login(
                text(id)?,
                generation,
                public,
                channel.started,
                &control,
            )?;
            send(
                &mut channel,
                &serde_json::json!({"message": encode_hex(challenge.message())}),
            )?;
            let mut signature = [0; 64];
            channel.read_exact(&mut signature).map_err(input_error)?;
            challenge.authenticate(&mut owner, &signature)?
        } else {
            let mut password = Zeroizing::new([0; 64]);
            channel.read_exact(&mut *password).map_err(input_error)?;
            owner.login(
                text(id)?,
                std::str::from_utf8(&*password).map_err(|_| "account_password_invalid")?,
                channel.started,
                &control,
            )?
        };
        run(&mut owner, session, &mut channel, &cancelled)
    })();
    close(owner, result)
}
fn run(
    owner: &mut UserDirectory,
    mut session: UserSession,
    channel: &mut Channel<'_>,
    cancelled: &AtomicBool,
) -> Result<(), &'static str> {
    let result = run_session(owner, &mut session, channel, cancelled);
    session.logout();
    result
}
fn run_session(
    owner: &mut UserDirectory,
    session: &mut UserSession,
    channel: &mut Channel<'_>,
    cancelled: &AtomicBool,
) -> Result<(), &'static str> {
    whoami(owner, session, channel, cancelled)?;
    write_stdout(format_args!("user_logged_in\n"))?;
    for _ in 0..32 {
        channel.deadline = (Instant::now() + Duration::from_secs(15)).min(session.expires());
        let control = MailControl::new(channel.deadline, cancelled);
        let mut operation = [0; 1];
        if channel.read(&mut operation).map_err(input_error)? == 0 {
            break;
        }
        match operation[0] {
            1 => whoami(owner, session, channel, cancelled)?,
            2 => break,
            3 => {
                let mut key = [0; 32];
                channel.read_exact(&mut key).map_err(input_error)?;
                let challenge =
                    owner.prepare_device_registration(session, &encode_hex(&key), &control)?;
                send(
                    channel,
                    &serde_json::json!({"message": encode_hex(challenge.message())}),
                )?;
                let mut signature = [0; 64];
                channel.read_exact(&mut signature).map_err(input_error)?;
                return finish(challenge.prove(&signature)?, channel);
            }
            4 => {
                let mut generation = [0; 8];
                channel.read_exact(&mut generation).map_err(input_error)?;
                return finish(
                    owner.prepare_device_revocation(
                        session,
                        u64::from_be_bytes(generation),
                        &control,
                    )?,
                    channel,
                );
            }
            5 => serve_authority(owner, session, channel, cancelled)?,
            6 => return rotate_password(owner, session, channel, &control),
            7 | 8 => {
                let mut fingerprint = [0; 32];
                channel.read_exact(&mut fingerprint).map_err(input_error)?;
                let status = owner.client_certificate_status(session, &fingerprint, &control)?;
                if operation[0] == 7 && status == ClientCertificateStatus::Unregistered {
                    let request =
                        owner.prepare_client_certificate_request(session, fingerprint, &control)?;
                    return finish(request, channel);
                }
                let (state, generation) = match status {
                    ClientCertificateStatus::Unregistered => ("unregistered", None),
                    ClientCertificateStatus::Pending(generation) => {
                        ("pending", Some(generation.to_string()))
                    }
                    ClientCertificateStatus::Approved(generation) => {
                        ("approved", Some(generation.to_string()))
                    }
                };
                owner.with_session(session, &control, |_, current| {
                    current()?;
                    send(
                        channel,
                        &serde_json::json!({"state":state,"deviceGeneration":generation}),
                    )
                })?;
            }
            _ => return Err("account_command_invalid"),
        }
    }
    write_stdout(format_args!("user_logged_out\n"))
}
fn rotate_password(
    owner: &mut UserDirectory,
    session: &mut UserSession,
    channel: &mut Channel<'_>,
    control: &MailControl<'_>,
) -> Result<(), &'static str> {
    let mut password = Zeroizing::new([0; 64]);
    channel.read_exact(&mut *password).map_err(input_error)?;
    let prepared = owner.prepare_password_rotation(
        session,
        std::str::from_utf8(&*password).map_err(|_| "account_password_invalid")?,
        control,
    )?;
    send(
        channel,
        &serde_json::json!({
            "recordHash": prepared.candidate().record_hash(),
            "revision": prepared.candidate().revision(),
            "revokesAllDevices": true,
        }),
    )?;
    let mut hash = [0; 32];
    channel.read_exact(&mut hash).map_err(input_error)?;
    channel.end_input()?;
    let selection = prepared.commit(&encode_hex(&hash), channel)?;
    write_stdout(format_args!(
        "user_password_changed {}\n",
        selection.record_hash()
    ))
    .map_err(|_| "user_password_rotation_unknown")
}
fn close(owner: UserDirectory, result: Result<(), &'static str>) -> Result<(), &'static str> {
    finish_cleanup(result, owner.close())
}
fn finish_cleanup(
    result: Result<(), &'static str>,
    closed: Result<(), &'static str>,
) -> Result<(), &'static str> {
    match (result, closed) {
        (result, Ok(())) => result,
        (Err(error), Err(_)) if error.contains("unknown") => Err("account_unknown_cleanup_failed"),
        (_, Err(_)) => Err("account_cleanup_failed"),
    }
}
fn serve_authority(
    owner: &mut UserDirectory,
    session: &mut UserSession,
    channel: &mut Channel<'_>,
    cancelled: &AtomicBool,
) -> Result<(), &'static str> {
    use ekdys_peer::{Control, Listener, account::SCOPE};
    let mut public = [0; 42];
    channel.read_exact(&mut public).map_err(input_error)?;
    let address = std::net::SocketAddrV4::new(
        std::net::Ipv4Addr::new(public[0], public[1], public[2], public[3]),
        u16::from_be_bytes([public[4], public[5]]),
    );
    ekdys_peer::validate_address(address, true)?;
    let count = u32::from_be_bytes(
        public[6..10]
            .try_into()
            .map_err(|_| "account_input_invalid")?,
    );
    if !(1..=64).contains(&count) {
        return Err("account_input_invalid");
    }
    let pairing = read_pairing(channel, &public[10..], SCOPE)?;
    let control = MailControl::new(channel.deadline, cancelled);
    owner.with_session(session, &control, |_, current| current())?;
    let idle = channel.idle_observer();
    let stopped = || !idle();
    let network = Control::new(Instant::now(), &stopped).with_deadline(channel.deadline);
    let listener = Listener::bind(address, &network)?.with_admission(owner.connection_admission()?);
    send(
        channel,
        &serde_json::json!({"address":listener.local_addr()?.to_string(),"instance":owner.authority_instance()?}),
    )?;
    for _ in 0..count {
        owner.with_session(session, &control, |_, current| current())?;
        owner.serve_user_device_status(session, &listener, pairing.fresh(), &network, &control)?;
    }
    owner.with_session(session, &control, |_, current| current())
}
fn whoami(
    owner: &mut UserDirectory,
    session: &mut UserSession,
    channel: &mut Channel<'_>,
    cancelled: &AtomicBool,
) -> Result<(), &'static str> {
    let control = MailControl::new(channel.deadline, cancelled);
    owner.with_session(session, &control, |identity, current| {
        current()?;
        send(
            channel,
            &serde_json::json!({"id": identity.id(), "role": identity.role()}),
        )
    })
}
fn finish(
    prepared: PreparedDeviceChange<'_, '_>,
    channel: &mut Channel<'_>,
) -> Result<(), &'static str> {
    send(
        channel,
        &serde_json::json!({"recordHash": prepared.candidate().record_hash(), "revision": prepared.candidate().revision(), "deviceGeneration": prepared.generation().to_string()}),
    )?;
    let mut hash = [0; 32];
    channel.read_exact(&mut hash).map_err(input_error)?;
    channel.end_input()?;
    let selection = prepared.commit(&encode_hex(&hash))?;
    send(channel, &serde_json::json!({"recordHash": selection.record_hash(), "revision": selection.revision()})).map_err(|_| "user_activation_unknown")?;
    write_stdout(format_args!(
        "user_devices_changed {}\n",
        selection.record_hash()
    ))
    .map_err(|_| "user_activation_unknown")
}
pub(in crate::app::accounts) fn send(
    channel: &mut Channel<'_>,
    value: &serde_json::Value,
) -> Result<(), &'static str> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| "account_channel_io")?;
    bytes.push(b'\n');
    channel
        .write_all(&bytes)
        .and_then(|()| channel.flush())
        .map_err(|_| "account_channel_io")
}

fn text(s: &OsString) -> Result<&str, &'static str> {
    s.to_str().ok_or("account_input_invalid")
}

pub(in crate::app::accounts) fn read_pairing(
    channel: &mut Channel<'_>,
    pin: &[u8],
    scope: &str,
) -> Result<ekdys_peer::Pairing, &'static str> {
    ekdys_peer::Pairing::read_local(channel, pin, scope)
}
