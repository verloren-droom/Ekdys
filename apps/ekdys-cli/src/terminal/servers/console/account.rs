//! Human input and presentation only; the original Registry and directory own
//! configuration, authentication, authorization and commitment.
use super::*;
use ekdys_cli::servers::{DeviceLogin, HostPasswordLogin, PasswordLogin};
use ekdys_peer::account::{
    DeviceSelection, devices,
    password::UserSelection,
    session::{AccountSession, MAX_COMMANDS},
};
use std::io::{self, Write};
mod email;
mod management;

pub(super) fn handles(operation: &str) -> bool {
    matches!(
        operation,
        "manage"
            | "login-password"
            | "login-password-only"
            | "login-device"
            | "register-device"
            | "revoke-device"
            | "rotate-password"
            | "register"
            | "registration-status"
            | "recover"
            | "change-email"
    )
}

pub(super) fn run(
    terminal: &Console,
    registry: &Registry,
    operation: &str,
) -> Result<(), &'static str> {
    if operation == "manage" {
        return management::run(terminal, registry);
    }
    if matches!(
        operation,
        "register" | "registration-status" | "recover" | "change-email"
    ) {
        return email::run(terminal, registry, operation);
    }
    let plugin = if matches!(operation, "login-password" | "login-password-only") {
        None
    } else {
        Some((package(terminal)?, terminal.line("Plugin instance: ", 64)?))
    };
    let authority = terminal.line(
        "Independently selected live directory instance (64 hex): ",
        64,
    )?;
    let deployment = terminal.line("Independently selected deployment (64 hex): ", 64)?;
    let user = terminal.line("Ordinary user ID (user: plus 32 hex): ", 37)?;
    let selection = UserSelection::new(&authority, &deployment, &user)?;
    let (chain, key) = if operation == "login-password-only" {
        (Zeroizing::new(Vec::new()), Zeroizing::new(Vec::new()))
    } else {
        let chain_path = terminal.line("Public client certificate chain PEM file: ", 4096)?;
        let chain = Zeroizing::new(
            files::read(Path::new(chain_path.as_str()), 32768, false)
                .map_err(|_| "server_client_chain_invalid")?,
        );
        let encoded = terminal.line(
            "TLS private key PEM bytes (hex, from independent custody): ",
            65536,
        )?;
        (chain, decode(&encoded)?)
    };
    // All material and the one selected operation are collected before opening
    // the original 15 second conversation. Human waits never refresh it.
    if operation == "login-device" {
        let (package, instance) = plugin.ok_or("server_arguments_invalid")?;
        let generation = terminal.line("Selected device generation: ", 20)?;
        let public = terminal.line("Selected device public key (64 hex): ", 64)?;
        let device = DeviceSelection::new(&authority, &deployment, &user, &generation, &public)?;
        let deadline = deadline(terminal);
        let cancelled = || terminal.check().is_err();
        return registry.login(
            DeviceLogin {
                package: &package,
                instance: &instance,
                selection: &device,
                chain: &chain,
                key,
            },
            &Control::new(deadline, &cancelled),
            |message| sign(terminal, message, deadline),
            |session, current| {
                commands(
                    terminal,
                    session,
                    current,
                    &selection,
                    Some(&generation),
                    deadline,
                )
            },
            |value, current| present(terminal, &value, current, deadline),
        );
    }
    let password = terminal.line(
        "Current account password: ",
        ekdys_peer::account::password::MAX_USER_PASSWORD_BYTES,
    )?;
    let password = ekdys_peer::account::password::user_password(&password)?;
    let request = match operation {
        "register-device" => {
            let key = terminal.line("Register device public key (64 hex): ", 64)?;
            Some(devices::Request::Register(
                parse_hex(&key)
                    .filter(|v| *v != [0; 32])
                    .ok_or("peer_account_selection_invalid")?,
            ))
        }
        "revoke-device" => {
            let generation = terminal.line("Revoke device generation: ", 20)?;
            Some(devices::Request::Revoke(
                generation
                    .parse::<u64>()
                    .ok()
                    .filter(|v| *v != 0 && v.to_string() == *generation)
                    .ok_or("peer_account_selection_invalid")?,
            ))
        }
        _ => None,
    };
    let deadline = deadline(terminal);
    let cancelled = || terminal.check().is_err();
    let control = Control::new(deadline, &cancelled);
    let Some((package, instance)) = plugin else {
        return registry.login_password(
            HostPasswordLogin {
                selection: &selection,
                chain: &chain,
                key,
                password,
                target: None,
            },
            &control,
            |session, current| commands(terminal, session, current, &selection, None, deadline),
            |value, current| present(terminal, &value, current, deadline),
        );
    };
    let login = PasswordLogin {
        package: &package,
        instance: &instance,
        selection: &selection,
        chain: &chain,
        key,
        password,
    };
    match operation {
        "register-device" | "revoke-device" => registry.manage_devices(login, request.ok_or("server_arguments_invalid")?, &control,
            |message| sign(terminal, message, deadline),
            |candidate| {
                show(terminal, &device_result(candidate, "prepared"), deadline)?;
                confirm(terminal, deadline)
            },
            |candidate, current| present(terminal, &device_result(&candidate, "committed"), current, deadline)),
        "rotate-password" => registry.rotate_password(login, &control,
            |candidate| {
                show(terminal, &serde_json::json!({"state":"prepared", "recordHash":encode_hex(&candidate.hash), "revision":candidate.revision, "revokesAllDevices":true}), deadline)?;
                confirm(terminal, deadline)
            },
            |receipt, current| {
                current()?;
                terminal.show_until(b"Save the following new password independently; it is delivered once and all old devices are revoked.\n", deadline)?;
                receipt.deliver(Delivery { terminal, current, deadline })?;
                current()?;
                if terminal.line_until("Confirm the new password and recordHash were independently saved. Type SAVED: ", 5, deadline)?.as_str() != "SAVED" {
                    return Err("terminal_confirmation");
                }
                current()
            }),
        _ => Err("server_arguments_invalid"),
    }
}

fn deadline(terminal: &Console) -> Instant {
    (Instant::now() + Duration::from_secs(15)).min(terminal.deadline())
}
fn decode(encoded: &str) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    if encoded.is_empty() || encoded.len() > 65536 || !encoded.len().is_multiple_of(2) {
        return Err("server_client_key_invalid");
    }
    let mut decoded = Zeroizing::new(vec![0; encoded.len() / 2]);
    ekdys_core::encoding::decode_hex(encoded, &mut decoded).ok_or("server_client_key_invalid")?;
    Ok(decoded)
}
fn show(terminal: &Console, value: &Value, deadline: Instant) -> Result<(), &'static str> {
    let json = Zeroizing::new(serde_json::to_vec(value).map_err(|_| "server_result_invalid")?);
    terminal.show_until(&json, deadline)?;
    terminal.show_until(b"\n", deadline)
}
fn present(
    terminal: &Console,
    value: &Value,
    current: &dyn Fn() -> Result<(), &'static str>,
    deadline: Instant,
) -> Result<(), &'static str> {
    current()?;
    show(terminal, value, deadline)?;
    current()
}
fn sign(terminal: &Console, message: &[u8], deadline: Instant) -> Result<[u8; 64], &'static str> {
    show(
        terminal,
        &serde_json::json!({"message":encode_hex(message)}),
        deadline,
    )?;
    let signature = terminal.line_until(
        "Signature (128 hex, from independent signer): ",
        128,
        deadline,
    )?;
    parse_hex(&signature).ok_or("peer_account_signature_invalid")
}
fn confirm(terminal: &Console, deadline: Instant) -> Result<[u8; 32], &'static str> {
    let hash = terminal.line_until(
        "Independently save then paste the exact candidate recordHash to commit: ",
        64,
        deadline,
    )?;
    parse_hex(&hash).ok_or("peer_account_confirmation_invalid")
}
fn device_result(candidate: &devices::Candidate, state: &str) -> Value {
    serde_json::json!({"state":state, "operation":if candidate.operation==3 {"register"}else{"revoke"}, "recordHash":encode_hex(&candidate.hash), "revision":candidate.revision, "deviceGeneration":candidate.generation.to_string()})
}
fn commands(
    terminal: &Console,
    session: &mut AccountSession<'_, '_, '_>,
    current: &dyn Fn() -> Result<(), &'static str>,
    selection: &UserSelection,
    generation: Option<&str>,
    deadline: Instant,
) -> Result<Value, &'static str> {
    let identity = |state| {
        let mut value = serde_json::json!({
            "state":state, "id":ekdys_core::encoding::encode_user_id(&selection.user), "role":"user",
            "authority":encode_hex(&selection.instance), "deployment":encode_hex(&selection.deployment)
        });
        if let Some(generation) = generation {
            value["deviceGeneration"] = generation.into();
        } else {
            value["authentication"] = "password".into();
        }
        value
    };
    present(terminal, &identity("logged-in"), current, deadline)?;
    for _ in 0..MAX_COMMANDS {
        current()?;
        let command = terminal.line_until("Account command (whoami/logout): ", 6, deadline)?;
        current()?;
        match command.as_str() {
            "whoami" => {
                session.whoami()?;
                present(terminal, &identity("logged-in"), current, deadline)?;
            }
            "logout" => {
                session.logout()?;
                return Ok(identity("logged-out"));
            }
            _ => return Err("peer_account_command_invalid"),
        }
    }
    Err("peer_account_logout_required")
}

/// Consume the protocol's one-use receipt directly into the private terminal.
/// No raw credential getter, intermediate JSON Value or nonzeroing string.
struct Delivery<'a> {
    terminal: &'a Console,
    current: &'a dyn Fn() -> Result<(), &'static str>,
    deadline: Instant,
}
impl Write for Delivery<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (self.current)()
            .and_then(|()| self.terminal.show_until(bytes, self.deadline))
            .and_then(|()| (self.current)())
            .map_err(io::Error::other)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        (self.current)()
            .and_then(|()| self.terminal.show_until(b"", self.deadline))
            .map_err(io::Error::other)
    }
}
