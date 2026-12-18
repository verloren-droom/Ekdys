//! Human terminal adapter for the original account and encrypted mail owners.
//! No secret files, environment inputs, automatic retries or network listener.
use super::{
    mail::{Selection, read_roots},
    setup::{TIMEOUT, USAGE},
};
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_private::terminal::{Console, summary};
use ekdys_server::accounts::{
    AccountKey, AdministratorPlan, AdministratorSession, RecoveryKey,
    mail::{
        MailControl, MailError,
        configuration::{
            MailConfigurationKey, MailLimits, PAYLOAD_LIMIT, PreparedMailConfiguration, load_mailer,
        },
        smtp::{SmtpConfiguration, SmtpMode},
    },
    verification::EmailChallenges,
};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{Ed25519KeyPair, KeyPair},
};
use serde::Serialize;
use std::{
    ffi::OsString, fs, os::unix::fs::DirBuilderExt, path::Path, sync::atomic::AtomicBool,
    time::Instant,
};
use zeroize::Zeroizing;

pub(super) fn command(arguments: &[OsString], log: Option<&Path>) -> Result<(), &'static str> {
    let [area, mode, rest @ ..] = arguments else {
        return Err(USAGE);
    };
    let mode = mode.to_str().ok_or(USAGE)?;
    match (area.to_str(), mode, rest) {
        (Some("admin"), "init", [directory]) => summary::run(log, "admin", mode, || {
            initialize(Path::new(directory), None)
        }),
        (Some("mail"), "init", [directory, roots]) => summary::run(log, "mail", mode, || {
            initialize(Path::new(directory), Some(&read_roots(Path::new(roots))?))
        }),
        (
            Some("mail"),
            "configure" | "sender" | "limits" | "test" | "finish-initialization",
            [_, _, _, _, _, _],
        ) => summary::run(log, "mail", mode, || {
            let selected = Selection::parse(&arguments[1..])?;
            if mode != "configure" && selected.expected.is_none() {
                return Err("mail_configuration_hash_invalid");
            }
            with_terminal(|terminal| {
                let mut session = login(terminal, &selected)?;
                let outcome = match mode {
                    "configure" => configure(terminal, &selected, &mut session).map(|_| ()),
                    "sender" => sender(terminal, &selected, &mut session),
                    "limits" => limits(terminal, &selected, &mut session),
                    "finish-initialization" => {
                        finish_initialization(terminal, &selected, &mut session)
                    }
                    _ => test(terminal, &selected, &mut session),
                };
                session.logout();
                outcome
            })
        }),
        _ => Err(USAGE),
    }
}

fn initialize(directory: &Path, roots: Option<&[u8]>) -> Result<(), &'static str> {
    if !directory.is_absolute() {
        return Err("account_setup_absolute_directory_required");
    }
    with_terminal(|terminal| setup(terminal, directory, roots))
}

fn with_terminal(
    run: impl FnOnce(&Console) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let mut terminal = Console::open(TIMEOUT)?;
    let result = (|| {
        terminal.confirm(
            "Use your own private terminal, with recording/sharing disabled. Secret deliveries stay in terminal scrollback.\nType PRIVATE to continue (all input has no echo): ", "PRIVATE",
        )?;
        run(&terminal)
    })();
    // A restoration failure must be visible even after a successful operation.
    // Never undo/retry records or mail because result delivery/cleanup failed.
    terminal.restore()?;
    result
}

fn key(terminal: &Console, prompt: &str) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let text = terminal.line(prompt, 64)?;
    parse_hex(&text)
        .map(Zeroizing::new)
        .ok_or("account_terminal_key_invalid")
}
fn login(
    terminal: &Console,
    selected: &Selection<'_>,
) -> Result<AdministratorSession, &'static str> {
    let root = key(
        terminal,
        "Administrator root (64 hex, from independent custody): ",
    )?;
    let password = terminal.line("Administrator password (64 hex): ", 64)?;
    selected.plan()?.login(
        selected.admin,
        AccountKey::new(root)?,
        &password,
        terminal.started(),
        &|| terminal.check(),
    )
}
fn random() -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let mut bytes = Zeroizing::new([0; 32]);
    SystemRandom::new()
        .fill(&mut *bytes)
        .map_err(|_| "account_random_failed")?;
    Ok(bytes)
}
fn deliver(terminal: &Console, label: &str, bytes: &[u8]) -> Result<(), &'static str> {
    let hex = Zeroizing::new(encode_hex(bytes));
    terminal.show(label.as_bytes())?;
    terminal.show(hex.as_bytes())?;
    terminal.show(b"\n")
}
fn setup(terminal: &Console, directory: &Path, roots: Option<&[u8]>) -> Result<(), &'static str> {
    terminal.confirm(
        "Create a new private deployment at the selected directory? Type CREATE: ",
        "CREATE",
    )?;
    // No recursive creation, reuse, scan, overwrite or cleanup on failure. All
    // encrypted publications continue to use the private_file owner.
    fs::DirBuilder::new()
        .mode(0o700)
        .create(directory)
        .map_err(|_| "account_setup_new_directory_required")?;
    for name in ["administrator", "mail"] {
        if name == "mail" && roots.is_none() {
            continue;
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .create(directory.join(name))
            .map_err(|_| "account_setup_directory_failed")?;
    }
    let admin = directory.join("administrator/record.enc");
    let mail = directory.join("mail/record.enc");
    let deployment = encode_hex(&*random()?);
    let root = random()?;
    let mail_root = roots.map(|_| random()).transpose()?;
    let seed = random()?;
    terminal.show(b"Save these independently in your password manager; no recovery/key file is created.\nDeployment: ")?;
    terminal.show(deployment.as_bytes())?;
    terminal.show(b"\n")?;
    deliver(terminal, "Administrator root: ", &*root)?;
    if let Some(mail_root) = &mail_root {
        deliver(terminal, "Mail root: ", &**mail_root)?;
    }
    deliver(terminal, "Recovery signing seed: ", &*seed)?;
    let (public, signature) = {
        let pair =
            Ed25519KeyPair::from_seed_unchecked(&*seed).map_err(|_| "account_random_failed")?;
        let public = encode_hex(pair.public_key().as_ref());
        terminal.show(format!("Recovery public key: {public}\n").as_bytes())?;
        let confirm = if roots.is_some() {
            "Confirm independently saved deployment, both roots and recovery seed. Type SAVED: "
        } else {
            "Confirm independently saved deployment, administrator root and recovery seed. Type SAVED: "
        };
        terminal.confirm(confirm, "SAVED")?;
        let mut enrollment = Vec::from(&b"Ekdys administrator recovery enrollment\0\x01"[..]);
        enrollment
            .extend_from_slice(&parse_hex::<32>(&deployment).ok_or("account_deployment_invalid")?);
        enrollment.extend_from_slice(pair.public_key().as_ref());
        let signature: [u8; 64] = pair
            .sign(&enrollment)
            .as_ref()
            .try_into()
            .map_err(|_| "account_recovery_key_invalid")?;
        (public, signature)
    };
    drop(seed);
    let initialized = AdministratorPlan::new(&deployment, None)?.initialize(
        &admin,
        AccountKey::new(root)?,
        RecoveryKey::new(&public)?,
        &signature,
        &|| terminal.check(),
    )?;
    // Keep consumption of the password in the original account owner. The only
    // delivery buffer is zeroizing; it is never sent to stdout or a file.
    let mut delivery = Zeroizing::new(Vec::with_capacity(768));
    let administrator = initialized.deliver(&mut *delivery)?;
    terminal
        .show(b"Administrator created. Save password and recordHash from this private delivery:\n")
        .and_then(|()| terminal.show(&delivery))
        .map_err(|_| "account_delivery_unknown")?;
    drop(delivery);
    terminal.confirm(
        "Confirm independently saved password and administrator recordHash. Type SAVED: ",
        "SAVED",
    )?;
    let selected = Selection {
        admin: &admin,
        deployment: &deployment,
        admin_hash: administrator.record_hash(),
        path: &mail,
        expected: None,
        roots: roots.unwrap_or_default().to_vec(),
    };
    let mut session = login(terminal, &selected)?;
    let outcome = (|| {
        let Some(mail_root) = mail_root else {
            return terminal.show(b"Administrator sign-in verified.\n");
        };
        // The setup owner already holds the one generated mail root. The
        // configure/resume path instead reads it from independent custody.
        let hash = configure_with_key(
            terminal,
            &selected,
            &mut session,
            MailConfigurationKey::new(mail_root)?,
        )?;
        let answer = terminal.line(
            "Configuration saved. Test one mail now? Type TEST, or Enter to finish: ",
            4,
        )?;
        if answer.is_empty() {
            return Ok(());
        }
        if answer.as_str() != "TEST" {
            return Err("account_terminal_confirmation");
        }
        test(
            terminal,
            &Selection {
                expected: Some(&hash),
                ..selected
            },
            &mut session,
        )
    })();
    session.logout();
    outcome
}

fn payload(terminal: &Console) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mode = match terminal.line("SMTP mode [LOGIN / OAUTH2]: ", 6)?.as_str() {
        "" | "LOGIN" => SmtpMode::ImplicitTlsLogin,
        "OAUTH2" => SmtpMode::StartTlsOAuth2,
        _ => return Err("mail_configuration_invalid"),
    };
    let host = terminal.line(
        "SMTP certificate hostname (lowercase ASCII, provider setting): ",
        253,
    )?;
    let address = terminal.line(
        "Explicit public IPv4 (independently selected; no automatic DNS change): ",
        15,
    )?;
    let port = terminal
        .line("SMTP port: ", 5)?
        .parse::<u16>()
        .map_err(|_| "mail_configuration_invalid")?;
    #[derive(Serialize)]
    struct Endpoint<'a> {
        version: u8,
        host: &'a str,
        address: &'a str,
        port: u16,
        mode: SmtpMode,
    }
    let endpoint = serde_json::to_vec(&Endpoint {
        version: 1,
        host: &host,
        address: &address,
        port,
        mode,
    })
    .map_err(|_| "mail_configuration_invalid")?;
    let smtp = SmtpConfiguration::from_json(&endpoint)?;
    let administrator =
        terminal.line("Administrator login mailbox (default SMTP sender): ", 254)?;
    if !ekdys_peer::account::email::valid_mailbox(&administrator) {
        return Err("mail_address_invalid");
    }
    let explicit = terminal.line(
        "SMTP sender/login mailbox (Enter uses administrator mailbox): ",
        254,
    )?;
    let mailbox = if explicit.is_empty() {
        administrator
    } else {
        explicit
    };
    let authorization = read_smtp_authorization(terminal, mode, true)?;
    #[derive(Serialize)]
    struct Payload<'a> {
        smtp: SmtpConfiguration,
        mailbox: &'a str,
        authorization: &'a str,
        limits: MailLimits,
    }
    let limits = read_limits(terminal)?;
    let mut encoded = Zeroizing::new(Vec::with_capacity(PAYLOAD_LIMIT));
    serde_json::to_writer(
        &mut *encoded,
        &Payload {
            smtp,
            mailbox: &mailbox,
            authorization: &authorization,
            limits,
        },
    )
    .map_err(|_| "mail_configuration_invalid")?;
    if encoded.len() > PAYLOAD_LIMIT {
        return Err("mail_configuration_invalid");
    }
    Ok(encoded)
}
fn read_smtp_authorization(
    terminal: &Console,
    mode: SmtpMode,
    allow_pending: bool,
) -> Result<Zeroizing<String>, &'static str> {
    let prompt = match mode {
        SmtpMode::ImplicitTlsLogin => {
            "SMTP client authorization code (not your mailbox password): "
        }
        SmtpMode::StartTlsOAuth2 => {
            "Delegated SMTP.Send access token (from the authorized sender): "
        }
    };
    if allow_pending {
        terminal.show(b"Press Enter to enter the sender credential later in the client.\n")?;
    }
    let value = terminal.line(prompt, mode.authorization_limit())?;
    if value.is_empty() && !allow_pending {
        return Err("mail_credentials_invalid");
    }
    Ok(value)
}

fn sender(
    terminal: &Console,
    selected: &Selection<'_>,
    session: &mut AdministratorSession,
) -> Result<(), &'static str> {
    let root = MailConfigurationKey::new(key(
        terminal,
        "Mail root (64 hex, independent of administrator root): ",
    )?)?;
    let expected = selected.expected.ok_or("mail_configuration_hash_invalid")?;
    let check = || terminal.check();
    let (current, mode) =
        session.mail_sender(selected.path, expected, &root, &selected.roots, &check)?;
    terminal.show(b"Current SMTP sender: ")?;
    terminal.show(current.as_bytes())?;
    terminal.show(b"\n")?;
    let mailbox = terminal.line("New SMTP sender/login mailbox (Enter to exit): ", 254)?;
    if mailbox.is_empty() {
        return Ok(());
    }
    if !ekdys_peer::account::email::valid_mailbox(&mailbox) {
        return Err("mail_address_invalid");
    }
    let authorization = read_smtp_authorization(terminal, mode, false)?;
    let prepared = session.prepare_mail_sender(
        selected.path,
        expected,
        root,
        (mailbox, authorization),
        &selected.roots,
        &check,
    )?;
    publish(terminal, prepared).map(|_| ())
}

fn configure(
    terminal: &Console,
    selected: &Selection<'_>,
    session: &mut AdministratorSession,
) -> Result<String, &'static str> {
    let root = key(
        terminal,
        "Mail root (64 hex, independent of administrator root): ",
    )?;
    configure_with_key(
        terminal,
        selected,
        session,
        MailConfigurationKey::new(root)?,
    )
}
fn configure_with_key(
    terminal: &Console,
    selected: &Selection<'_>,
    session: &mut AdministratorSession,
    root: MailConfigurationKey,
) -> Result<String, &'static str> {
    let payload = payload(terminal)?;
    let check = || terminal.check();
    let prepared = session.prepare_mail_configuration(
        selected.path,
        selected.expected,
        root,
        payload,
        &selected.roots,
        &check,
    )?;
    publish(terminal, prepared)
}
fn publish(
    terminal: &Console,
    prepared: PreparedMailConfiguration<'_>,
) -> Result<String, &'static str> {
    terminal.show(
        format!(
            "Mail candidate hash: {}\nRevision: {}\n",
            prepared.record_hash(),
            prepared.revision()
        )
        .as_bytes(),
    )?;
    if let Some(hash) = prepared.initialization_hash() {
        terminal.show(
            format!("Initialization selection (save for explicit recovery only): {hash}\n")
                .as_bytes(),
        )?;
    }
    let confirmation = terminal.line(
        "Independently save then paste the exact candidate hash to publish: ",
        64,
    )?;
    let hash = prepared.commit(&confirmation)?;
    terminal
        .show(format!("Mail configuration committed: {hash}\n").as_bytes())
        .map_err(|_| "mail_configuration_delivery_unknown")?;
    Ok(hash)
}
fn show_limits(terminal: &Console, limits: MailLimits) -> Result<(), &'static str> {
    terminal.show(format!("邮件额度（只在当前私密终端显示）：\n发送 {} 次 / {} 秒；单邮箱冷却 {} 秒\n验证 {} 次 / {} 秒；单邮箱最多 {} 次 / 300 秒\n验证码有效期 {} 秒；每挑战最多 {} 次尝试\n",
        limits.sends_per_window, limits.send_window_seconds, limits.mailbox_cooldown_seconds,
        limits.verifications_per_window, limits.verification_window_seconds, limits.verifications_per_mailbox,
        limits.challenge_lifetime_seconds, limits.challenge_attempts).as_bytes())
}
fn read_limits(terminal: &Console) -> Result<MailLimits, &'static str> {
    let answer = terminal.line("邮件额度：DEFAULT 使用默认值，CUSTOM 按顺序逐项设置： ", 7)?;
    let limits = match answer.as_str() {
        "DEFAULT" => MailLimits::default(),
        "CUSTOM" => MailLimits {
            sends_per_window: number(terminal, "每发送窗口次数 [1-8]： ")?,
            send_window_seconds: number(terminal, "发送窗口秒数 [60-300]： ")?,
            mailbox_cooldown_seconds: number(terminal, "单邮箱发送冷却秒数 [60-300]： ")?,
            verifications_per_window: number(terminal, "每验证窗口次数 [1-64]： ")?,
            verification_window_seconds: number(terminal, "验证窗口秒数 [60-300]： ")?,
            verifications_per_mailbox: number(terminal, "单邮箱300秒内验证次数 [1-5]： ")?,
            challenge_lifetime_seconds: number(terminal, "验证码有效秒数 [60-300]： ")?,
            challenge_attempts: number(terminal, "每挑战尝试次数 [1-5]： ")?,
        },
        _ => return Err("mail_limits_choice_invalid"),
    }
    .validate()?;
    show_limits(terminal, limits)?;
    Ok(limits)
}
pub(super) fn number<T: std::str::FromStr>(
    terminal: &Console,
    prompt: &str,
) -> Result<T, &'static str> {
    let text = terminal.line(prompt, 3)?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err("mail_limits_number_invalid");
    }
    text.parse().map_err(|_| "mail_limits_number_invalid")
}
fn limits(
    terminal: &Console,
    selected: &Selection<'_>,
    session: &mut AdministratorSession,
) -> Result<(), &'static str> {
    let root = MailConfigurationKey::new(key(
        terminal,
        "Mail root (64 hex, independent of administrator root): ",
    )?)?;
    let expected = selected.expected.ok_or("mail_configuration_hash_invalid")?;
    show_limits(
        terminal,
        session.mail_limits(selected.path, expected, &root, &selected.roots, &|| {
            terminal.check()
        })?,
    )?;
    let answer = terminal.line("只查看请输入 SHOW；修改请输入 CHANGE（保留已用额度）： ", 6)?;
    match answer.as_str() {
        "SHOW" => Ok(()),
        "CHANGE" => {
            let limits = read_limits(terminal)?;
            let check = || terminal.check();
            let prepared = session.prepare_mail_limits(
                selected.path,
                expected,
                root,
                limits,
                &selected.roots,
                &check,
            )?;
            publish(terminal, prepared).map(|_| ())
        }
        _ => Err("mail_limits_choice_invalid"),
    }
}

fn finish_initialization(
    terminal: &Console,
    selected: &Selection<'_>,
    session: &mut AdministratorSession,
) -> Result<(), &'static str> {
    let root = key(
        terminal,
        "Mail root for interrupted initialization (64 hex): ",
    )?;
    terminal.confirm("Complete only the independently selected unfinished mail configuration. No mail will be sent. Type FINISH: ", "FINISH")?;
    let hash = session.finish_mail_initialization(
        selected.path,
        selected.expected.ok_or("mail_configuration_hash_invalid")?,
        MailConfigurationKey::new(root)?,
        &selected.roots,
        &|| terminal.check(),
    )?;
    terminal
        .show(
            format!("Mail configuration initialized. Independently save active hash: {hash}\n")
                .as_bytes(),
        )
        .map_err(|_| "mail_configuration_delivery_unknown")
}
fn test(
    terminal: &Console,
    selected: &Selection<'_>,
    session: &mut AdministratorSession,
) -> Result<(), &'static str> {
    let root = key(
        terminal,
        "Mail root for selected encrypted configuration (64 hex): ",
    )?;
    let mailer = load_mailer(
        selected.path,
        selected.deployment,
        selected.expected.ok_or("mail_configuration_hash_invalid")?,
        MailConfigurationKey::new(root)?,
        &selected.roots,
        &|| terminal.check(),
    )?;
    let recipient = terminal.line("Test recipient mailbox (must be controlled by you): ", 254)?;
    terminal.show(b"Send exactly ONE Ekdys registration-verification test to: ")?;
    terminal.show(recipient.as_bytes())?;
    terminal.show(format!("\nSender is the authenticated SMTP mailbox in configuration {}. No account will be created.\n", selected.expected.ok_or("mail_configuration_hash_invalid")?).as_bytes())?;
    terminal.confirm(
        "Confirm target and one external delivery. Type SEND ONCE: ",
        "SEND ONCE",
    )?;
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(terminal.deadline(), &cancelled);
    let mut challenges =
        EmailChallenges::new(selected.deployment).map_err(|_| "account_mail_test_rejected")?;
    // Retain just one bounded recipient copy for matching the returned code.
    let verify_recipient = Zeroizing::new(recipient.to_string());
    let issued = session.issue_mail_test(&mut challenges, recipient, &mailer, &control)?;
    // Drop the selected SMTP credentials before waiting on the mailbox/user.
    drop(mailer);
    match issued.submission {
        Ok(()) => {
            terminal.show(b"Provider accepted the message; inbox delivery is not yet proven.\n")?
        }
        Err(MailError::DeliveryUnknown) => terminal.show(
            b"Delivery UNKNOWN. Do not resend. Check the same mailbox for the original code.\n",
        )?,
        Err(_) => return Err("account_mail_test_not_sent"),
    }
    terminal.check()?;
    if Instant::now() >= issued.expires {
        return Err("account_mail_test_expired");
    }
    let code = terminal.line_until(
        "Eight-digit code from your mailbox (Enter to finish without verification): ",
        8,
        issued.expires,
    )?;
    if code.is_empty() {
        terminal.show(b"Inbox verification incomplete; no retry performed.\n")?;
        return Err("account_mail_test_unverified");
    }
    let proof = challenges
        .verify(issued.id, verify_recipient, code, &control)
        .map_err(|e| e.account_error("account_mail_test_code_rejected"))?;
    drop(proof);
    // Verification of mail possession cannot revive a revoked admin session.
    session.whoami(std::io::sink(), &|| terminal.check())?;
    terminal.show(b"Inbox code verified once. No user/account/session was created.\n")
}
