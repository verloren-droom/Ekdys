//! Fixed service management through the original encrypted local controller.
use super::{
    account_transport::{Transport, with_channel},
    server_frames::*,
};
#[cfg(unix)]
use ekdys_cli::servers::{AdministratorLogin, Registry, RegistryKey, ServerAccess};
use ekdys_cli::{server_channel::LocalCipher, server_profile::Control};
use ekdys_core::encoding::{encode_hex, parse_hex};
#[cfg(unix)]
use ekdys_executor::local_channel::LocalChannel;
#[cfg(unix)]
use ekdys_peer::account::password::UserSelection;
use ekdys_peer::account::{
    management::Action,
    password::{Credential, LoginName},
};
use serde::Deserialize;
use std::cell::{Cell, RefCell};
#[cfg(unix)]
use std::path::Path;
use zeroize::Zeroizing;

#[cfg(unix)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start<'a> {
    server: &'a str,
    authority: &'a str,
    deployment: &'a str,
    user: &'a str,
    action: Action,
    #[serde(deserialize_with = "secret_text")]
    password: Zeroizing<String>,
    #[serde(deserialize_with = "secret_text")]
    chain: Zeroizing<String>,
    #[serde(deserialize_with = "secret_text")]
    key: Zeroizing<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm<'a> {
    confirmation: &'a str,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublicStart<'a> {
    profile: String,
    connection_sha256: &'a str,
    user: &'a str,
    action: Action,
    #[serde(default, deserialize_with = "optional_secret")]
    password: Option<Zeroizing<String>>,
    #[serde(default, deserialize_with = "optional_secret")]
    remember: Option<Zeroizing<String>>,
    #[serde(default, deserialize_with = "optional_secret")]
    resume: Option<Zeroizing<String>>,
    #[serde(default)]
    revoke: bool,
}

pub(super) fn open(expected: &str) -> Result<(), &'static str> {
    if parse_hex::<32>(expected).is_none_or(|value| value == [0; 32]) {
        return Err("server_arguments_invalid");
    }
    with_channel(|channel| {
        let cipher = LocalCipher::new(read_root(channel)?, expected)?;
        run_public(expected, &cipher, channel)
    })
}

fn run_public(
    expected: &str,
    cipher: &LocalCipher,
    channel: &mut dyn Transport,
) -> Result<(), &'static str> {
    let payload = request(channel, cipher)?;
    let start: PublicStart<'_> = parse_request(&payload)?;
    let server = selected_public_profile(&start.profile, start.connection_sha256, expected)?;
    let (authority, deployment) = server
        .password_selection()?
        .ok_or("server_profile_invalid")?;
    let selected = LoginName::parse(authority, deployment, start.user)?;
    if start.revoke && start.action != Action::Status {
        return Err("server_request_invalid");
    }
    let credential =
        Credential::from_public(start.password, start.remember, start.resume, start.revoke)?;
    let action = start.action;
    exchange(
        (cipher, channel),
        (action, authority, deployment),
        |action, control, confirm, finished| {
            server.manage_public(&selected, credential, action, control, confirm, finished)
        },
    )
}

#[cfg(unix)]
pub(super) fn run(
    path: &Path,
    profile: &str,
    expected: &str,
    key: RegistryKey,
    cipher: &LocalCipher,
    channel: &mut LocalChannel<'_>,
) -> Result<(), &'static str> {
    let payload = request(channel, cipher)?;
    let start: Start<'_> = parse_request(&payload)?;
    let selected = UserSelection::new(start.authority, start.deployment, start.user)?;
    exchange(
        (cipher, channel),
        (start.action, start.authority, start.deployment),
        |action, control, confirm, finished| {
            let registry = Registry::open(path, profile, expected, key, control)?;
            let result = registry.manage_server(
                AdministratorLogin {
                    access: ServerAccess {
                        server: start.server,
                        chain: start.chain.as_bytes(),
                        key: Zeroizing::new(start.key.as_bytes().to_vec()),
                    },
                    selected: &selected,
                    password: start.password,
                },
                action,
                control,
                confirm,
                finished,
            );
            match (result, registry.close()) {
                (result, Ok(())) => result,
                (Err(error), Err(_)) if error.contains("unknown") => {
                    Err("server_registry_unknown_cleanup_failed")
                }
                (_, Err(_)) => Err("server_registry_cleanup_failed"),
            }
        },
    )
}

type ConfirmAction<'a> = &'a dyn Fn(&[u8; 32]) -> Result<[u8; 32], &'static str>;
type FinishAction<'a> = &'a dyn Fn(
    Zeroizing<Vec<u8>>,
    &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str>;

fn exchange(
    (cipher, channel): (&LocalCipher, &mut dyn Transport),
    (action, authority, deployment): (Action, &str, &str),
    manage: impl FnOnce(
        Action,
        &Control<'_>,
        ConfirmAction<'_>,
        FinishAction<'_>,
    ) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let reading = Cell::new(false);
    let deadline = channel.deadline();
    let channel = RefCell::new(channel);
    let cancelled = || !reading.get() && !channel.borrow().peer_is_idle();
    let control = Control::new(deadline, &cancelled);
    let confirmation_action = &action.clone();
    manage(
        action,
        &control,
        &|hash| {
            reading.set(true);
            let mut owner = channel.borrow_mut();
            deliver(
                &mut **owner,
                cipher,
                1,
                &serde_json::json!({"state":"confirmation-required", "action": confirmation_action, "deployment":deployment, "instance":authority, "confirmation":encode_hex(hash)}),
            )?;
            let payload = request(&mut **owner, cipher)?;
            drop(owner);
            let confirmed: Confirm<'_> = parse_request(&payload)?;
            reading.set(false);
            control.check()?;
            parse_hex(confirmed.confirmation).ok_or("server_request_invalid")
        },
        &|receipt, current| {
            current()?;
            let envelope = cipher.seal(2, receipt)?;
            current()?;
            let mut channel = channel.borrow_mut();
            channel
                .write_all(&[2])
                .and_then(|()| channel.write_all(&(envelope.len() as u32).to_be_bytes()))
                .and_then(|()| channel.write_all(&envelope))
                .and_then(|()| channel.flush())
                .map_err(input_error)
        },
    )
}
