//! Local administrator inspection and mutations using the sole directory.
use super::*;
use ekdys_core::encoding::parse_hex;
use ekdys_server::accounts::{
    AccountKey, AdministratorPlan, AdministratorSession,
    mail::{
        MailError,
        configuration::{MailConfigurationKey, load_mailer},
    },
    verification::EmailChallenges,
};

pub(in super::super) fn command(args: &[OsString]) -> Result<(), &'static str> {
    let [mode, admin, deployment, admin_hash, path, extra @ ..] = args else {
        return Err("account_input_invalid");
    };
    match (mode.to_str(), extra.len()) {
        (Some("--initialize-users"), 0)
        | (Some("--finish-users-initialization"), 1)
        | (Some("--inspect-users"), 1)
        | (Some("--disable-user"), 2)
        | (Some("--revoke-user-devices"), 3)
        | (Some("--decide-client-certificate"), 5)
        | (Some("--register-user"), 4) => {}
        _ => return Err("account_input_invalid"),
    }
    let deployment = text(deployment)?;
    let plan = AdministratorPlan::new(deployment, Some(text(admin_hash)?))?;
    if !extra.is_empty() && parse_hex::<32>(text(&extra[0])?).is_none() {
        return Err("user_directory_hash_invalid");
    }
    if mode == "--register-user" && parse_hex::<32>(text(&extra[2])?).is_none() {
        return Err("mail_configuration_hash_invalid");
    }
    if matches!(
        mode.to_str(),
        Some("--disable-user" | "--revoke-user-devices" | "--decide-client-certificate")
    ) && text(&extra[1])?
        .strip_prefix("user:")
        .and_then(parse_hex::<16>)
        .is_none()
    {
        return Err("user_directory_user_invalid");
    }
    if mode == "--revoke-user-devices" {
        device_selection(text(&extra[2])?)?;
    }
    if mode == "--decide-client-certificate" {
        certificate_decision(&extra[2..])?;
    }
    let input = io::stdin();
    let mut channel = Channel::new(input.as_fd())?;
    let mut credentials = Zeroizing::new([0; 96]);
    channel.read_exact(&mut *credentials).map_err(input_error)?;
    let deadline = channel.deadline;
    let check = || before(deadline);
    let mut key = Zeroizing::new([0; 32]);
    key.copy_from_slice(&credentials[..32]);
    let mut session = plan.login(
        Path::new(admin),
        AccountKey::new(key)?,
        std::str::from_utf8(&credentials[32..]).map_err(|_| "account_password_invalid")?,
        channel.started,
        &check,
    )?;
    drop(credentials);
    let result = execute(
        &mut session,
        mode,
        Path::new(path),
        deployment,
        extra,
        &mut channel,
    );
    session.logout();
    result
}

fn before(deadline: Instant) -> Result<(), &'static str> {
    if Instant::now() >= deadline {
        Err("account_deadline")
    } else {
        Ok(())
    }
}

fn execute(
    session: &mut AdministratorSession,
    mode: &OsString,
    path: &Path,
    deployment: &str,
    extra: &[OsString],
    channel: &mut Channel<'_>,
) -> Result<(), &'static str> {
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(channel.deadline, &cancelled);
    let mut key = Zeroizing::new([0; 32]);
    channel.read_exact(&mut *key).map_err(input_error)?;
    let key = UserDirectoryKey::new(key)?;
    if mode == "--initialize-users" {
        let prepared = session.prepare_user_directory(path, key, &control)?;
        proposal(channel, prepared.selection())?;
        let confirmation = confirm(channel)?;
        let owner = prepared.commit(&confirmation)?;
        let result = (|| {
            proposal(channel, &owner.selection()?).map_err(|_| "user_activation_unknown")?;
            write_stdout(format_args!("users_initialized\n")).map_err(|_| "user_activation_unknown")
        })();
        return close(owner, result);
    }
    if mode == "--finish-users-initialization" {
        channel.end_input()?;
        let owner = session.finish_user_initialization(path, text(&extra[0])?, key, &control)?;
        let result = (|| {
            proposal(channel, &owner.selection()?)
                .map_err(|_| "user_directory_initialization_unknown")?;
            write_stdout(format_args!("users_initialization_finished\n"))
                .map_err(|_| "user_directory_initialization_unknown")
        })();
        return close(owner, result);
    }
    let mut owner = UserDirectory::open(path, deployment, text(&extra[0])?, key, &control)?;
    let result = if mode == "--inspect-users" {
        (|| {
            channel.end_input()?;
            session.inspect_users(&mut owner, &mut *channel, &control)?;
            write_stdout(format_args!("users_inspected\n"))
        })()
    } else if mode == "--disable-user" {
        (|| {
            let prepared =
                session.prepare_user_disablement(&mut owner, text(&extra[1])?, &control)?;
            proposal(channel, prepared.candidate())?;
            let selection = prepared.commit(&confirm(channel)?)?;
            proposal(channel, &selection).map_err(|_| "user_activation_unknown")?;
            write_stdout(format_args!("user_disabled\n")).map_err(|_| "user_activation_unknown")
        })()
    } else if mode == "--revoke-user-devices" {
        (|| {
            let prepared = session.prepare_user_device_revocation(
                &mut owner,
                text(&extra[1])?,
                device_selection(text(&extra[2])?)?,
                &control,
            )?;
            proposal(channel, prepared.candidate())?;
            let selection = prepared.commit(&confirm(channel)?)?;
            proposal(channel, &selection).map_err(|_| "user_device_revocation_unknown")?;
            write_stdout(format_args!("user_devices_revoked\n"))
                .map_err(|_| "user_device_revocation_unknown")
        })()
    } else if mode == "--decide-client-certificate" {
        (|| {
            let (request, approve) = certificate_decision(&extra[2..])?;
            let prepared = session.prepare_client_certificate_decision(
                &mut owner,
                text(&extra[1])?,
                request,
                approve,
                &control,
            )?;
            proposal(channel, prepared.candidate())?;
            let selection = prepared.commit(&confirm(channel)?)?;
            proposal(channel, &selection).map_err(|_| "user_client_approval_unknown")?;
            let state = if approve { "approved" } else { "rejected" };
            write_stdout(format_args!("client_certificate_{state}\n"))
                .map_err(|_| "user_client_approval_unknown")
        })()
    } else {
        register(session, &mut owner, deployment, extra, channel, &cancelled)
    };
    close(owner, result)
}

fn proposal(
    channel: &mut Channel<'_>,
    selected: &ekdys_server::accounts::users::DirectorySelection,
) -> Result<(), &'static str> {
    send(
        channel,
        &serde_json::json!({"recordHash":selected.record_hash(),"revision":selected.revision()}),
    )
}

fn confirm(channel: &mut Channel<'_>) -> Result<String, &'static str> {
    let mut confirmation = [0; 32];
    channel.read_exact(&mut confirmation).map_err(input_error)?;
    channel.end_input()?;
    Ok(encode_hex(&confirmation))
}

fn register(
    session: &mut AdministratorSession,
    owner: &mut UserDirectory,
    deployment: &str,
    extra: &[OsString],
    channel: &mut Channel<'_>,
    cancelled: &AtomicBool,
) -> Result<(), &'static str> {
    // The workflow's five-minute parent never advances. SMTP and the final
    // activation each retain their own <=15s limit inside that same parent.
    let parent = channel
        .started
        .checked_add(Duration::from_secs(300))
        .ok_or("account_deadline")?;
    let roots = super::super::mail::read_roots(Path::new(&extra[3]))?;
    let mut key = Zeroizing::new([0; 32]);
    channel.read_exact(&mut *key).map_err(input_error)?;
    let deadline = channel.deadline;
    let mailer = load_mailer(
        Path::new(&extra[1]),
        deployment,
        text(&extra[2])?,
        MailConfigurationKey::new(key)?,
        &roots,
        &|| before(deadline),
    )?;
    let mut length = [0; 2];
    channel.read_exact(&mut length).map_err(input_error)?;
    let length = usize::from(u16::from_be_bytes(length));
    if !(3..=254).contains(&length) {
        return Err("account_recipient_invalid");
    }
    let mut recipient = Zeroizing::new(vec![0; length]);
    channel.read_exact(&mut recipient).map_err(input_error)?;
    let recipient = Zeroizing::new(
        std::str::from_utf8(&recipient)
            .map_err(|_| "account_recipient_invalid")?
            .to_owned(),
    );
    let mut challenges =
        EmailChallenges::new(deployment).map_err(|_| "account_registration_rejected")?;
    let control = MailControl::new(deadline, cancelled);
    let issued =
        session.issue_registration(&mut challenges, recipient.clone(), &mailer, &control)?;
    drop(mailer);
    let state = match issued.submission {
        Ok(()) => "accepted",
        Err(MailError::DeliveryUnknown) => "unknown",
        Err(_) => return Err("account_registration_not_sent"),
    };
    send(channel, &serde_json::json!({"state":state}))?;
    channel.deadline = parent.min(issued.expires).min(session.expires());
    let mut code = Zeroizing::new([0; 8]);
    channel.read_exact(&mut *code).map_err(input_error)?;
    channel.deadline = (Instant::now() + Duration::from_secs(15)).min(channel.deadline);
    let control = MailControl::new(channel.deadline, cancelled);
    let verified = challenges
        .verify(
            issued.id,
            recipient,
            Zeroizing::new(
                std::str::from_utf8(&*code)
                    .map_err(|_| "account_registration_rejected")?
                    .to_owned(),
            ),
            &control,
        )
        .map_err(|_| "account_registration_rejected")?;
    drop(code);
    let prepared = session.prepare_user_activation(owner, verified, &control)?;
    send(
        channel,
        &serde_json::json!({"id":prepared.candidate().id(),"role":"user", "recordHash":prepared.candidate().selection().record_hash(),"revision":prepared.candidate().selection().revision()}),
    )?;
    let activated = prepared.commit(&confirm(channel)?)?;
    session.deliver_user_credentials(owner, activated, channel, &control)?;
    write_stdout(format_args!("user_registered\n")).map_err(|_| "user_activation_unknown")
}

pub(super) fn certificate_decision(
    args: &[OsString],
) -> Result<((u64, [u8; 32]), bool), &'static str> {
    let [generation, fingerprint, decision] = args else {
        return Err("account_input_invalid");
    };
    let generation = device_selection(text(generation)?)?.ok_or("user_device_unknown")?;
    let fingerprint = parse_hex(text(fingerprint)?)
        .filter(|value| *value != [0; 32])
        .ok_or("user_device_key_invalid")?;
    let approve = match text(decision)? {
        "approve" => true,
        "reject" => false,
        _ => return Err("account_input_invalid"),
    };
    Ok(((generation, fingerprint), approve))
}

fn device_selection(value: &str) -> Result<Option<u64>, &'static str> {
    if value == "ALL" {
        return Ok(None);
    }
    let generation = value.parse::<u64>().map_err(|_| "user_device_unknown")?;
    if generation == 0 || generation.to_string() != value {
        return Err("user_device_unknown");
    }
    Ok(Some(generation))
}
