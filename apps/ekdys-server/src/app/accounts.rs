//! Local account commands. One verified anonymous socket owns all secrets.
use super::write_stdout;
use ekdys_server::accounts::{
    AccountKey, AdministratorPlan, PreparedAdministratorChange, RecoveryKey,
};
use std::{
    ffi::OsString,
    io::{self, Read},
    os::fd::AsFd,
    path::Path,
    time::Instant,
};
use zeroize::Zeroizing;
mod channel;
mod mail;
mod management;
mod session;
mod terminal;
mod users;
use channel::Channel;
pub(super) use users::plugin_application;
#[cfg(feature = "media")]
pub(in crate::app) use users::plugin_media;

const USAGE: &str = concat!(
    "usage: ekdys-server --serve-admin FILE DEPLOYMENT ADMIN_HASH REQUESTS SECONDS [--password-only] [--announcements FILE] [--registration-approvals FILE] [--native-update PREFIX PUBLIC_KEY ROOTS_PEM CRLS_PEM] [--user-directory FILE INSTANCE | --managed-user-directory]\n",
    "       ekdys-server --initialize-announcements FILE DEPLOYMENT\n",
    "       ekdys-server --initialize-registration-approvals FILE DEPLOYMENT\n",
    "       ekdys-server --initialize-admin FILE DEPLOYMENT RECOVERY_PUBLIC_KEY\n",
    "       ekdys-server --admin-terminal setup NEW_DIRECTORY\n",
    "       ekdys-server --check-admin FILE DEPLOYMENT EXPECTED_HASH\n",
    "       ekdys-server --login-admin FILE DEPLOYMENT EXPECTED_HASH\n",
    "       ekdys-server --login-user FILE DEPLOYMENT EXPECTED_HASH USER_ID\n",
    "       ekdys-server --users-terminal change-email USER_FILE DEPLOYMENT USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM\n",
    "       ekdys-server --login-device FILE DEPLOYMENT EXPECTED_HASH USER_ID DEVICE_GENERATION DEVICE_PUBLIC_KEY\n",
    "       ekdys-server --serve-device FILE DEPLOYMENT EXPECTED_HASH USER_ID DEVICE_GENERATION DEVICE_PUBLIC_KEY\n",
    "       ekdys-server --serve-user FILE DEPLOYMENT EXPECTED_HASH USER_ID [--password-only]\n",
    "       ekdys-server --serve-user-session FILE DEPLOYMENT EXPECTED_HASH USER_ID [--approved-client] [--plugin-sessions] [--announcements FILE]\n",
    "       ekdys-server --serve-user-session FILE DEPLOYMENT EXPECTED_HASH USER_ID --password-only [--reconnect] [--announcements FILE]\n",
    "       ekdys-server --serve-user-devices FILE DEPLOYMENT EXPECTED_HASH USER_ID\n",
    "       ekdys-server --serve-user-password FILE DEPLOYMENT EXPECTED_HASH USER_ID\n",
    "       ekdys-server --serve-user-email USER_FILE DEPLOYMENT USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM APPROVAL_FILE [WORKFLOWS SECONDS]\n",
    "       ekdys-server --serve-registration USER_FILE DEPLOYMENT USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM APPROVAL_FILE [WORKFLOWS SECONDS [--login [--publish-services]]]\n",
    "       ekdys-server --initialize-users ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE\n",
    "       ekdys-server --finish-users-initialization ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH\n",
    "       ekdys-server --disable-user ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID\n",
    "       ekdys-server --revoke-user-devices ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID GENERATION_OR_ALL\n",
    "       ekdys-server --decide-client-certificate ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID GENERATION FINGERPRINT approve|reject\n",
    "       ekdys-server --inspect-users ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH\n",
    "       ekdys-server --register-user ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM\n",
    "       ekdys-server --users-terminal initialize|finish-initialization|limits|inspect|disable|revoke-devices|register|recover ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE [USER_HASH | USER_HASH USER_ID | USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM]\n",
    "       ekdys-server --users-terminal media-permission ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH (requires media build; exact target via private terminal)\n",
    "       ekdys-server --users-terminal media-history ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH (private archive/revoke or inspect)\n",
    "       ekdys-server --users-terminal decide-client-certificate ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID GENERATION FINGERPRINT approve|reject\n",
    "       ekdys-server --rotate-admin FILE DEPLOYMENT EXPECTED_HASH\n",
    "       ekdys-server --recover-admin FILE DEPLOYMENT EXPECTED_HASH\n",
    "       ekdys-server --rotate-admin-recovery FILE DEPLOYMENT EXPECTED_HASH NEW_RECOVERY_PUBLIC_KEY\n",
    "       ekdys-server --configure-mail ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE new|MAIL_HASH TRUST_ROOTS_PEM\n",
    "       ekdys-server --mail-terminal setup NEW_DIRECTORY TRUST_ROOTS_PEM\n",
    "       ekdys-server --mail-terminal configure ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE new|MAIL_HASH TRUST_ROOTS_PEM\n",
    "       ekdys-server --mail-terminal sender|limits|finish-initialization|test ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM\n",
    "stdin: verified anonymous AF_UNIX stream socketpair, one 15s deadline (register-user: 300s parent; initial/final operations <=15s)\n",
    "initialize: key32 + enrollment_signature64 then SHUT_WR\n",
    "check: key32 + password64 then SHUT_WR\n",
    "login: key32 + password64; keep open for whoami(1), logout(2), rotate(3), rotate-recovery(4)\n",
    "user-login: key32 + password64; keep open for whoami(1), logout(2), register-device(3), revoke-device(4), own-device-status(5), rotate-password(6)\n",
    "device-login: key32; receive fresh challenge; signature64; keep open for whoami(1), logout(2)\n",
    "remote serve: key32; receive activation-required; independently activate instance; current address6+pin32+name_length2+name+TLS materials; then account listener materials\n",
    "register-device: public_key32; receive challenge; signature64; receive proposal; hash32 then SHUT_WR\n",
    "user-management: admin_key32 + admin_password64 + user_key32; exact proposal hash32 then SHUT_WR\n",
    "finish-users-initialization: management credentials then SHUT_WR; explicitly finish only independently selected empty directory\n",
    "register-user: management credentials + mail_key32 + recipient_length_u16be + recipient; receive mail state; code8; receive proposal; hash32 then SHUT_WR\n",
    "revoke-device: generation8be; receive proposal; hash32 then SHUT_WR\n",
    "user rotate-password: current_password64; receive public proposal; hash32 then SHUT_WR; receive one-time new credential; all old password/device sessions revoked\n",
    "session rotate-recovery: new_public_key64hex; receive proposal; hash32 + old_signature64 + new_signature64 then SHUT_WR\n",
    "rotate: key32 + password64; receive proposal; candidate_hash32 then SHUT_WR\n",
    "recover: key32; receive proposal; candidate_hash32 + signature64 then SHUT_WR\n",
    "rotate-recovery: key32; receive proposal; candidate_hash32 + old_signature64 + new_signature64 then SHUT_WR\n",
    "configure-mail: admin_key32 + password64 + mail_key32 + payload_length_u32be + payload_json; receive hash/revision; candidate_hash32 then SHUT_WR\n",
    "passwords use that socket only; persist the proposal before acknowledging\n",
);

enum Operation {
    Initialize(RecoveryKey),
    Check,
    Login,
    Rotate,
    Recover,
    RotateRecovery(RecoveryKey),
}
pub(super) enum Approval {
    Password,
    Recovery,
    RecoveryRotation,
}

pub(super) fn command(arguments: &[OsString]) -> Option<Result<(), &'static str>> {
    let mode = arguments.first()?;
    if mode == "--serve-admin" {
        return Some(management::command(arguments));
    }
    if mode == "--initialize-announcements" {
        return Some(initialize_announcements(arguments));
    }
    if mode == "--initialize-registration-approvals" {
        return Some(initialize_registration_approvals(arguments));
    }
    if mode == "--serve-user-email" || mode == "--serve-registration" {
        return Some(users::serve_email(arguments));
    }
    if mode == "--users-terminal" {
        return Some(users::terminal_command(arguments));
    }
    if matches!(
        mode.to_str(),
        Some(
            "--initialize-users"
                | "--finish-users-initialization"
                | "--disable-user"
                | "--revoke-user-devices"
                | "--decide-client-certificate"
                | "--inspect-users"
                | "--register-user"
        )
    ) {
        return Some(users::manage(arguments));
    }
    if mode == "--serve-device"
        || mode == "--serve-user"
        || mode == "--serve-user-session"
        || mode == "--serve-user-devices"
        || mode == "--serve-user-password"
    {
        return Some(users::serve_device(arguments));
    }
    if mode == "--mail-terminal" || mode == "--admin-terminal" {
        return Some(terminal::command(arguments));
    }
    if mode == "--login-user" || mode == "--login-device" {
        return Some(users::command(arguments));
    }
    if mode == "--configure-mail" {
        return Some(mail::configure(arguments));
    }
    if mode == "--help-accounts" {
        return Some(if arguments.len() == 1 {
            write_stdout(format_args!("{USAGE}"))
        } else {
            Err(USAGE)
        });
    }
    if !matches!(
        mode.to_str(),
        Some(
            "--initialize-admin"
                | "--check-admin"
                | "--login-admin"
                | "--rotate-admin"
                | "--recover-admin"
                | "--rotate-admin-recovery"
        )
    ) {
        return None;
    }
    Some(execute(arguments))
}

fn announcement_key(channel: &mut Channel<'_>) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    deployment_key(channel, "announcement-key-required")
}

fn deployment_key(
    channel: &mut Channel<'_>,
    state: &str,
) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let mut key = Zeroizing::new([0; 32]);
    users::send(channel, &serde_json::json!({"state":state}))?;
    channel.read_exact(&mut *key).map_err(input_error)?;
    Ok(key)
}

fn initialize_registration_approvals(arguments: &[OsString]) -> Result<(), &'static str> {
    let [_, path, deployment] = arguments else {
        return Err(USAGE);
    };
    let input = io::stdin();
    let mut channel = Channel::new(input.as_fd())?;
    let key = deployment_key(&mut channel, "registration-approval-key-required")?;
    channel.end_input()?;
    ekdys_server::accounts::registration::RegistrationApprovals::initialize(
        Path::new(path),
        deployment.to_str().ok_or("account_input_invalid")?,
        key,
    )?;
    write_stdout(format_args!("registration_approvals_initialized\n"))
        .map_err(|_| "account_unknown")
}

fn initialize_announcements(arguments: &[OsString]) -> Result<(), &'static str> {
    let [_, path, deployment] = arguments else {
        return Err(USAGE);
    };
    let input = io::stdin();
    let mut channel = Channel::new(input.as_fd())?;
    let key = announcement_key(&mut channel)?;
    channel.end_input()?;
    ekdys_server::accounts::announcements::Announcements::initialize(
        Path::new(path),
        deployment
            .to_str()
            .ok_or("announcement_deployment_invalid")?,
        key,
    )?;
    write_stdout(format_args!("announcement_initialized\n")).map_err(|_| "announcement_unknown")
}

fn execute(arguments: &[OsString]) -> Result<(), &'static str> {
    let [mode, path, deployment, public, additional @ ..] = arguments else {
        return Err(USAGE);
    };
    let public = public.to_str().ok_or("account_input_invalid")?;
    let (operation, expected) = match (mode.to_str(), additional) {
        (Some("--initialize-admin"), []) => {
            (Operation::Initialize(RecoveryKey::new(public)?), None)
        }
        (Some("--check-admin"), []) => (Operation::Check, Some(public)),
        (Some("--login-admin"), []) => (Operation::Login, Some(public)),
        (Some("--rotate-admin"), []) => (Operation::Rotate, Some(public)),
        (Some("--recover-admin"), []) => (Operation::Recover, Some(public)),
        (Some("--rotate-admin-recovery"), [replacement]) => (
            Operation::RotateRecovery(RecoveryKey::new(
                replacement.to_str().ok_or("account_recovery_key_invalid")?,
            )?),
            Some(public),
        ),
        _ => return Err(USAGE),
    };
    let plan = AdministratorPlan::new(
        deployment.to_str().ok_or("account_deployment_invalid")?,
        expected,
    )?;
    let input = io::stdin();
    let mut channel = Channel::new(input.as_fd())?;
    let mut bytes = Zeroizing::new([0; 96]);
    let length = if matches!(operation, Operation::Recover | Operation::RotateRecovery(_)) {
        32
    } else {
        96
    };
    channel
        .read_exact(&mut bytes[..length])
        .map_err(input_error)?;
    if matches!(operation, Operation::Initialize(_) | Operation::Check) {
        channel.end_input()?;
    }
    let mut key = Zeroizing::new([0; 32]);
    key.copy_from_slice(&bytes[..32]);
    let key = AccountKey::new(key)?;
    let deadline = channel.deadline;
    let check = || {
        if Instant::now() < deadline {
            Ok(())
        } else {
            Err("account_deadline")
        }
    };
    match operation {
        Operation::Initialize(recovery) => {
            let proof = bytes[32..]
                .try_into()
                .map_err(|_| "account_input_invalid")?;
            let initialized = plan.initialize(Path::new(path), key, recovery, proof, &check)?;
            drop(bytes);
            let administrator = initialized.deliver(&mut channel)?;
            write_stdout(format_args!(
                "admin_initialized {}\n",
                administrator.record_hash()
            ))
            .map_err(|_| "account_delivery_unknown")
        }
        Operation::Check => {
            let password =
                std::str::from_utf8(&bytes[32..]).map_err(|_| "account_password_invalid")?;
            let administrator = plan.verify(Path::new(path), key, password, &check)?;
            drop(bytes);
            administrator.deliver(&mut channel)?;
            write_stdout(format_args!("admin_verified {}\n", administrator.id()))
        }
        Operation::Login => {
            let password =
                std::str::from_utf8(&bytes[32..]).map_err(|_| "account_password_invalid")?;
            let session = plan.login(Path::new(path), key, password, channel.started, &check)?;
            drop(bytes);
            session::run(session, &mut channel)
        }
        Operation::Rotate | Operation::Recover => {
            let recovery = matches!(operation, Operation::Recover);
            let password = if recovery {
                None
            } else {
                Some(std::str::from_utf8(&bytes[32..]).map_err(|_| "account_password_invalid")?)
            };
            let prepared = plan.prepare_change(Path::new(path), key, password, &check)?;
            drop(bytes);
            finish_change(
                prepared,
                if recovery {
                    Approval::Recovery
                } else {
                    Approval::Password
                },
                &mut channel,
                &check,
            )
        }
        Operation::RotateRecovery(replacement) => {
            let prepared =
                plan.prepare_recovery_rotation(Path::new(path), key, replacement, &check)?;
            drop(bytes);
            finish_change(prepared, Approval::RecoveryRotation, &mut channel, &check)
        }
    }
}

fn finish_change(
    prepared: PreparedAdministratorChange,
    approval: Approval,
    channel: &mut Channel<'_>,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let change = prepared.deliver(&mut *channel)?;
    let mut confirmation = [0; 160];
    let length = match approval {
        Approval::Password => 32,
        Approval::Recovery => 96,
        Approval::RecoveryRotation => 160,
    };
    channel
        .read_exact(&mut confirmation[..length])
        .map_err(input_error)?;
    channel.end_input()?;
    let hash = confirmation[..32].try_into().unwrap();
    let administrator = match approval {
        Approval::RecoveryRotation => change.commit_recovery_rotation(
            hash,
            confirmation[32..96].try_into().unwrap(),
            confirmation[96..].try_into().unwrap(),
            check,
        ),
        Approval::Recovery => {
            change.commit(hash, Some(confirmation[32..96].try_into().unwrap()), check)
        }
        Approval::Password => change.commit(hash, None, check),
    }?;
    administrator
        .deliver(channel)
        .map_err(|_| "account_delivery_unknown")?;
    write_stdout(format_args!(
        "admin_credentials_changed {}\n",
        administrator.record_hash()
    ))
    .map_err(|_| "account_delivery_unknown")
}

fn input_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::UnexpectedEof => "account_input_invalid",
        io::ErrorKind::TimedOut => "account_deadline",
        _ => "account_channel_io",
    }
}
