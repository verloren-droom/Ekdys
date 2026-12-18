//! Human consumer of the existing administrator, mail and directory owners.
use super::super::setup::{TIMEOUT, USAGE};
use super::*;
use ekdys_core::encoding::parse_hex;
use ekdys_private::terminal::{Console, summary};
use ekdys_server::accounts::{
    AccountKey, AdministratorPlan, AdministratorSession,
    mail::{
        MailError,
        configuration::{MailConfigurationKey, load_mailer},
    },
    verification::EmailChallenges,
};
mod history;
#[cfg(feature = "media")]
mod media;

pub(in crate::app::accounts) fn command(
    args: &[OsString],
    log: Option<&Path>,
) -> Result<(), &'static str> {
    let [_, action, fields @ ..] = args else {
        return Err(USAGE);
    };
    let action = action.to_str().ok_or(USAGE)?;
    match (action, fields.len()) {
        ("change-email", 6) => {
            summary::run(log, "users", action, || super::email::command(&args[1..]))
        }
        ("init", 4)
        | (
            "finish-initialization" | "inspect" | "limits" | "media-permission" | "media-history",
            5,
        )
        | ("disable" | "revoke-devices", 6)
        | ("decide-client-certificate", 9)
        | ("register" | "recover", 8) => summary::run(log, "users", action, || execute(args)),
        _ => Err(USAGE),
    }
}

fn execute(args: &[OsString]) -> Result<(), &'static str> {
    let [_, action, admin, deployment, admin_hash, path, extra @ ..] = args else {
        return Err(USAGE);
    };
    #[cfg(not(feature = "media"))]
    if action == "media-permission" {
        return Err("media_component_unavailable");
    }
    let deployment = text(deployment)?;
    let plan = AdministratorPlan::new(deployment, Some(text(admin_hash)?))?;
    if !extra.is_empty() && parse_hex::<32>(text(&extra[0])?).is_none() {
        return Err("user_directory_hash_invalid");
    }
    if matches!(
        action.to_str(),
        Some("disable" | "revoke-devices" | "decide-client-certificate")
    ) && text(&extra[1])?
        .strip_prefix("user:")
        .and_then(parse_hex::<16>)
        .is_none()
    {
        return Err("user_directory_user_invalid");
    }
    if action == "decide-client-certificate" {
        super::management::certificate_decision(&extra[2..])?;
    }
    let roots = if action == "register" || action == "recover" {
        if parse_hex::<32>(text(&extra[2])?).is_none() {
            return Err("mail_configuration_hash_invalid");
        }
        Some(super::super::mail::read_roots(Path::new(&extra[3]))?)
    } else {
        None
    };
    let mut terminal = Console::open(TIMEOUT)?;
    let result = (|| {
        terminal.confirm("Use your own private terminal, with recording/sharing disabled. All input has no echo. Type PRIVATE: ", "PRIVATE")?;
        let root = key(
            &terminal,
            "Administrator root (64 hex, from independent custody): ",
        )?;
        let password = terminal.line("Administrator password (64 hex): ", 64)?;
        let mut session = plan.login(
            Path::new(admin),
            AccountKey::new(root)?,
            &password,
            terminal.started(),
            &|| terminal.check(),
        )?;
        drop(password);
        let outcome = manage(
            &terminal,
            &mut session,
            action,
            Path::new(path),
            deployment,
            extra,
            roots.as_deref(),
        );
        session.logout();
        outcome
    })();
    let restored = terminal.restore();
    match (result, restored) {
        (result, Ok(())) => result,
        (Err(error), Err(_)) if error.contains("unknown") => Err("account_unknown_cleanup_failed"),
        (_, Err(error)) => Err(error),
    }
}

pub(super) fn key(terminal: &Console, prompt: &str) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    parse_hex(&terminal.line(prompt, 64)?)
        .map(Zeroizing::new)
        .ok_or("account_terminal_key_invalid")
}
pub(super) fn confirmation(
    terminal: &Console,
    hash: &str,
    revision: u64,
    deadline: Instant,
) -> Result<Zeroizing<String>, &'static str> {
    terminal.show_until(
        format!("User directory candidate hash: {hash}\nRevision: {revision}\n").as_bytes(),
        deadline,
    )?;
    terminal.line_until(
        "Independently save then paste the exact candidate hash to publish: ",
        64,
        deadline,
    )
}
fn receipt(
    terminal: &Console,
    state: &str,
    selected: &ekdys_server::accounts::users::DirectorySelection,
) -> Result<(), &'static str> {
    terminal
        .show(
            format!(
                "{state} {} {}\n",
                selected.record_hash(),
                selected.revision()
            )
            .as_bytes(),
        )
        .map_err(|_| "user_activation_unknown")
}
fn manage(
    terminal: &Console,
    session: &mut AdministratorSession,
    action: &OsString,
    path: &Path,
    deployment: &str,
    extra: &[OsString],
    roots: Option<&[u8]>,
) -> Result<(), &'static str> {
    let root = key(
        terminal,
        "User directory root (64 hex, independent of other roots): ",
    )?;
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(terminal.deadline(), &cancelled);
    if action == "init" {
        let prepared =
            session.prepare_user_directory(path, UserDirectoryKey::new(root)?, &control)?;
        let confirmed = confirmation(
            terminal,
            prepared.selection().record_hash(),
            prepared.selection().revision(),
            control.deadline(),
        )?;
        let owner = prepared.commit(&confirmed)?;
        let result = owner
            .selection()
            .and_then(|selection| receipt(terminal, "users_initialized", &selection));
        return close(owner, result);
    }
    if action == "finish-initialization" {
        let deadline = (Instant::now() + Duration::from_secs(15)).min(control.deadline());
        if terminal.line_until("Finish initialization of this independently selected EMPTY directory only. Type FINISH: ", 6, deadline)?.as_str() != "FINISH" { return Err("account_terminal_confirmation"); }
        let control = MailControl::new(deadline, &cancelled);
        let owner = session.finish_user_initialization(
            path,
            text(&extra[0])?,
            UserDirectoryKey::new(root)?,
            &control,
        )?;
        let result = owner
            .selection()
            .and_then(|selected| receipt(terminal, "users_initialization_finished", &selected));
        return close(owner, result);
    }
    if action == "limits" {
        let mut owner = UserDirectory::open(
            path,
            deployment,
            text(&extra[0])?,
            UserDirectoryKey::new(root)?,
            &control,
        )?;
        let result = (|| {
            let old = session.user_limits(&mut owner, &control)?;
            terminal.show(
                format!(
                    "普通账号额度：{} 次登录 / {} 秒；普通会话 {} 秒\n",
                    old.login_attempts, old.login_window_seconds, old.session_lifetime_seconds
                )
                .as_bytes(),
            )?;
            let choice = terminal.line(
                "只查看请输入 SHOW；修改请输入 CHANGE（保留已用次数并撤销本目录旧会话）： ",
                6,
            )?;
            if choice.as_str() == "SHOW" {
                return Ok(());
            }
            if choice.as_str() != "CHANGE" {
                return Err("user_limits_choice_invalid");
            }
            let limits = ekdys_server::accounts::users::UserLimits {
                login_attempts: super::super::terminal::number(
                    terminal,
                    "每登录窗口次数 [1-8]： ",
                )?,
                login_window_seconds: super::super::terminal::number(
                    terminal,
                    "登录窗口秒数 [60-300]： ",
                )?,
                session_lifetime_seconds: super::super::terminal::number(
                    terminal,
                    "普通会话有效秒数 [60-900]： ",
                )?,
            }
            .validate()?;
            terminal.show(
                format!(
                    "新额度：{} 次 / {} 秒；会话 {} 秒\n",
                    limits.login_attempts,
                    limits.login_window_seconds,
                    limits.session_lifetime_seconds
                )
                .as_bytes(),
            )?;
            let prepared = session.prepare_user_limits(&mut owner, limits, &control)?;
            terminal.show(
                format!(
                    "Account limits candidate hash: {}\n",
                    prepared.record_hash()
                )
                .as_bytes(),
            )?;
            let confirmation = terminal.line("独立保存候选摘要后完整回输以提交： ", 64)?;
            prepared.commit(&confirmation)?;
            terminal
                .show(b"Account limits committed. Existing local sessions revoked.\n")
                .map_err(|_| "user_limits_delivery_unknown")
        })();
        return close(owner, result);
    }
    if action == "inspect" {
        let deadline = (Instant::now() + Duration::from_secs(15)).min(control.deadline());
        if terminal.line_until(
            "Display ordinary account mailboxes and registered device public keys in this private terminal. Type INSPECT: ",
            7,
            deadline,
        )?.as_str() != "INSPECT" {
            return Err("account_terminal_confirmation");
        }
        let control = MailControl::new(deadline, &cancelled);
        let mut owner = UserDirectory::open(
            path,
            deployment,
            text(&extra[0])?,
            UserDirectoryKey::new(root)?,
            &control,
        )?;
        let result = session.inspect_users(&mut owner, PrivateOutput(terminal, deadline), &control);
        return close(owner, result);
    }
    let mut owner = UserDirectory::open(
        path,
        deployment,
        text(&extra[0])?,
        UserDirectoryKey::new(root)?,
        &control,
    )?;
    let result = if action == "media-history" {
        history::manage(terminal, session, &mut owner)
    } else if action == "media-permission" {
        #[cfg(feature = "media")]
        {
            media::manage(terminal, session, &mut owner, path)
        }
        #[cfg(not(feature = "media"))]
        {
            Err("media_component_unavailable")
        }
    } else if action == "disable" {
        (|| {
            terminal.show(
                format!(
                    "Permanently disable the selected ordinary account {} in this directory.\n",
                    text(&extra[1])?
                )
                .as_bytes(),
            )?;
            terminal.confirm("Confirm selected target. Type DISABLE: ", "DISABLE")?;
            let prepared =
                session.prepare_user_disablement(&mut owner, text(&extra[1])?, &control)?;
            let hash = confirmation(
                terminal,
                prepared.candidate().record_hash(),
                prepared.candidate().revision(),
                control.deadline(),
            )?;
            receipt(terminal, "user_disabled", &prepared.commit(&hash)?)
        })()
    } else if action == "revoke-devices" {
        (|| {
            terminal.show(
                format!(
                    "Revoke selected ordinary account {} devices; password and identity remain.\n",
                    text(&extra[1])?
                )
                .as_bytes(),
            )?;
            let selected = terminal.line("Device generation (positive integer), or ALL: ", 20)?;
            let generation = if selected.as_str() == "ALL" {
                None
            } else {
                let value = selected.parse::<u64>().map_err(|_| "user_device_unknown")?;
                if value == 0 || value.to_string() != selected.as_str() {
                    return Err("user_device_unknown");
                }
                Some(value)
            };
            terminal.confirm(
                "Confirm selected account and device scope. Type REVOKE: ",
                "REVOKE",
            )?;
            let deadline = (Instant::now() + Duration::from_secs(15)).min(control.deadline());
            let control = MailControl::new(deadline, &cancelled);
            let prepared = session.prepare_user_device_revocation(
                &mut owner,
                text(&extra[1])?,
                generation,
                &control,
            )?;
            let hash = confirmation(
                terminal,
                prepared.candidate().record_hash(),
                prepared.candidate().revision(),
                control.deadline(),
            )?;
            let selected = prepared.commit(&hash)?;
            terminal
                .show_until(
                    format!(
                        "user_devices_revoked {} {}\n",
                        selected.record_hash(),
                        selected.revision()
                    )
                    .as_bytes(),
                    deadline,
                )
                .map_err(|_| "user_device_revocation_unknown")
        })()
    } else if action == "decide-client-certificate" {
        (|| {
            let (request, approve) = super::management::certificate_decision(&extra[2..])?;
            let id = text(&extra[1])?;
            let decision = if approve { "APPROVE" } else { "REJECT" };
            terminal.show(
                format!(
                    "{decision} client certificate for {id}\nGeneration: {}\nSHA-256: {}\n",
                    request.0,
                    encode_hex(&request.1)
                )
                .as_bytes(),
            )?;
            terminal.confirm("Type the certificate decision shown above: ", decision)?;
            let deadline = (Instant::now() + Duration::from_secs(15)).min(control.deadline());
            let control = MailControl::new(deadline, &cancelled);
            let pending = session
                .prepare_client_certificate_decision(&mut owner, id, request, approve, &control)?;
            let selected = pending.candidate();
            let hash = confirmation(
                terminal,
                selected.record_hash(),
                selected.revision(),
                deadline,
            )?;
            let committed = pending.commit(&hash)?;
            receipt(
                terminal,
                if approve {
                    "client_certificate_approved"
                } else {
                    "client_certificate_rejected"
                },
                &committed,
            )
            .map_err(|_| "user_client_approval_unknown")
        })()
    } else {
        verify_email(
            terminal,
            session,
            &mut owner,
            deployment,
            extra,
            roots.ok_or("mail_roots_invalid")?,
            action == "recover",
        )
    };
    close(owner, result)
}
fn verify_email(
    terminal: &Console,
    session: &mut AdministratorSession,
    owner: &mut UserDirectory,
    deployment: &str,
    extra: &[OsString],
    roots: &[u8],
    recovery: bool,
) -> Result<(), &'static str> {
    let cancelled = AtomicBool::new(false);
    let root = key(
        terminal,
        "Mail root for the selected encrypted configuration (64 hex): ",
    )?;
    let mailer = load_mailer(
        Path::new(&extra[1]),
        deployment,
        text(&extra[2])?,
        MailConfigurationKey::new(root)?,
        roots,
        &|| terminal.check(),
    )?;
    let recipient = if recovery {
        terminal.line("Recover ordinary account ID (user:32 hex): ", 37)?
    } else {
        terminal.line(
            "Register mailbox (must be controlled by the intended ordinary user): ",
            254,
        )?
    };
    if recovery {
        let deadline = (Instant::now() + Duration::from_secs(15)).min(terminal.deadline());
        session.inspect_user_recovery_target(
            owner,
            &recipient,
            PrivateOutput(terminal, deadline),
            &MailControl::new(deadline, &cancelled),
        )?;
        terminal.confirm("Confirm selected ordinary identity; recovery sends only to its original mailbox and revokes all old credentials/devices. Type RECOVER: ", "RECOVER")?;
    }
    terminal.show(b"Send exactly ONE verification message to: ")?;
    if recovery {
        terminal.show(b"the selected account's original verified mailbox")?;
    } else {
        terminal.show(recipient.as_bytes())?;
    }
    terminal.show(if recovery {
        b"\nSuccessful verification prepares replacement credentials for this existing ordinary account.\n"
    } else {
        b"\nSuccessful verification prepares a fixed user role, never administrator.\n"
    })?;
    terminal.confirm(
        "Confirm recipient and one external delivery. Type SEND ONCE: ",
        "SEND ONCE",
    )?;
    let deadline = (Instant::now() + Duration::from_secs(15)).min(terminal.deadline());
    let control = MailControl::new(deadline, &cancelled);
    let mut challenges =
        EmailChallenges::new(deployment).map_err(|_| "account_registration_rejected")?;
    let issued = if recovery {
        session.issue_user_recovery(owner, &mut challenges, &recipient, &mailer, &control)?
    } else {
        session.issue_registration(&mut challenges, recipient.clone(), &mailer, &control)?
    };
    drop(mailer);
    match issued.submission {
        Ok(()) => terminal.show(b"Provider accepted; inbox delivery is not yet proven.\n")?,
        Err(MailError::DeliveryUnknown) => terminal
            .show(b"Delivery UNKNOWN. Do not resend; check the original mailbox and code.\n")?,
        Err(_) => {
            return Err(if recovery {
                "user_recovery_not_sent"
            } else {
                "account_registration_not_sent"
            });
        }
    }
    use ekdys_peer::account::email::CodeFormat;
    let format = if recovery {
        CodeFormat::Recovery
    } else {
        CodeFormat::Decimal
    };
    let mut code = terminal.line_until(
        format.prompt(),
        format.bytes(),
        issued.expires.min(session.expires()),
    )?;
    code.make_ascii_uppercase();
    let deadline = (Instant::now() + Duration::from_secs(15))
        .min(terminal.deadline())
        .min(issued.expires)
        .min(session.expires());
    let control = MailControl::new(deadline, &cancelled);
    if recovery {
        let prepared = session.prepare_user_recovery(
            owner,
            &mut challenges,
            &recipient,
            (issued.id, code),
            &control,
        )?;
        terminal.show_until(b"Recovery will revoke the old password and ALL registered devices. Save the new credential securely after commitment.\n", control.deadline())?;
        let hash = confirmation(
            terminal,
            prepared.candidate().record_hash(),
            prepared.candidate().revision(),
            control.deadline(),
        )?;
        prepared.commit(&hash, PrivateOutput(terminal, control.deadline()))?;
        return Ok(());
    }
    let proof = challenges
        .verify(issued.id, recipient, code, &control)
        .map_err(|e| e.account_error("account_registration_rejected"))?;
    let prepared = session.prepare_user_activation(owner, proof, &control)?;
    terminal.show_until(
        format!(
            "Proposed ordinary identity: {}\n",
            prepared.candidate().id()
        )
        .as_bytes(),
        control.deadline(),
    )?;
    let hash = confirmation(
        terminal,
        prepared.candidate().selection().record_hash(),
        prepared.candidate().selection().revision(),
        control.deadline(),
    )?;
    let activated = prepared.commit(&hash)?;
    terminal.show_until(b"User activated. Save this one-time credential through the user's trusted secret channel:\n", control.deadline()).map_err(|_| "user_activation_unknown")?;
    session.deliver_user_credentials(
        owner,
        activated,
        PrivateOutput(terminal, control.deadline()),
        &control,
    )
}

pub(super) struct PrivateOutput<'a>(pub(super) &'a Console, pub(super) Instant);
impl Write for PrivateOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.show_until(bytes, self.1).map_err(io::Error::other)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.show_until(b"", self.1).map_err(io::Error::other)
    }
}
