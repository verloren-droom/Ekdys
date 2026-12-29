//! Remote account authority fronts the original local server control and publication owners.
use super::{Channel, input_error, users};
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_peer::{
    Control, Listener, Service,
    account::{
        management::{Action, SCOPE},
        services::{self, AdministratorService, Services},
    },
};
use ekdys_server::accounts::{
    AccountKey, AdministratorPlan,
    announcements::Announcements,
    registration::RegistrationApprovals,
    users::{UserDirectoryKey, UserInspection},
};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    ffi::OsString,
    io::{self, Read, Write},
    num::NonZeroU64,
    os::fd::AsFd,
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
mod logs;
mod maintenance;
mod native_update;
mod plan;
mod plugins;
mod process;
use native_update::NativeUpdate;
use plan::{PackageSelection, Plan};
use process::Process;

pub(super) const DEFAULT_LOG_PAGES: NonZeroU64 = NonZeroU64::new(512).unwrap();
const REQUEST_WINDOW: Duration = Duration::from_secs(60);

fn read_frame(channel: &mut Channel<'_>) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    read_frame_limited(channel, 65536)
}
fn read_frame_limited(
    channel: &mut Channel<'_>,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut length = [0; 4];
    channel.read_exact(&mut length).map_err(input_error)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > limit {
        return Err("management_input_limit");
    }
    let mut bytes = Zeroizing::new(vec![0; length]);
    channel.read_exact(&mut bytes).map_err(input_error)?;
    Ok(bytes)
}

pub(super) fn command(args: &[OsString]) -> Result<(), &'static str> {
    let [_, path, deployment, hash, requests, seconds, options @ ..] = args else {
        return Err("management_arguments_invalid");
    };
    let (password_only, options) = match options {
        [flag, rest @ ..] if flag == "--password-only" => (true, rest),
        _ => (false, options),
    };
    let (mailbox, options) = match options {
        [flag, rest @ ..] if flag == "--login-mailbox" && password_only => (true, rest),
        _ => (false, options),
    };
    let (log_pages, options) = match options {
        [flag, value, rest @ ..] if flag == "--log-pages" => (
            value
                .to_str()
                .and_then(|s| s.parse().ok())
                .ok_or("management_arguments_invalid")?,
            rest,
        ),
        _ => (DEFAULT_LOG_PAGES, options),
    };
    let (announcement_path, options) = match options {
        [flag, path, rest @ ..] if flag == "--announcements" => (Some(Path::new(path)), rest),
        _ => (None, options),
    };
    let (registration_path, options) = match options {
        [flag, path, rest @ ..] if flag == "--registration-approvals" => {
            (Some(Path::new(path)), rest)
        }
        _ => (None, options),
    };
    let (native_update, options) = match options {
        [flag, prefix, key, roots, crls, rest @ ..] if flag == "--native-update" => {
            (Some(NativeUpdate::parse(prefix, key, roots, crls)?), rest)
        }
        _ => (None, options),
    };
    let managed_directory = matches!(options, [flag] if flag == "--managed-user-directory");
    let user_directory = match options {
        [_] if managed_directory => None,
        [] => None,
        [flag, path, instance] if flag == "--user-directory" => {
            let instance = instance
                .to_str()
                .and_then(parse_hex)
                .filter(|id| *id != [0; 32])
                .ok_or("management_arguments_invalid")?;
            Some((Path::new(path), instance))
        }
        _ => return Err("management_arguments_invalid"),
    };
    let text = |s: &OsString| {
        s.to_str()
            .ok_or("management_arguments_invalid")
            .map(str::to_owned)
    };
    let requests = text(requests)?
        .parse::<u16>()
        .map_err(|_| "management_arguments_invalid")?;
    let seconds = text(seconds)?
        .parse::<u16>()
        .map_err(|_| "management_arguments_invalid")?;
    if !(1..=if password_only { 256 } else { 32 }).contains(&requests)
        || !(1..=if password_only { 3600 } else { 900 }).contains(&seconds)
    {
        return Err("management_arguments_invalid");
    }
    let deployment = text(deployment)?;
    let administrator = AdministratorPlan::new(&deployment, Some(&text(hash)?))?;
    let input = io::stdin();
    let mut channel = Channel::new(input.as_fd())?;
    let started = channel.started;
    let mut root = Zeroizing::new([0; 32]);
    channel.read_exact(&mut *root).map_err(input_error)?;
    let deadline = channel.deadline;
    let check = || {
        if Instant::now() < deadline {
            Ok(())
        } else {
            Err("management_deadline")
        }
    };
    let log_key = logs::log_key(&root);
    let owner = administrator.open(Path::new(path), AccountKey::new(root)?, &check)?;
    let selected = owner.current_selection();
    users::send(
        &mut channel,
        &json!({"state":"activation-required","owner":"administrator","instance":encode_hex(&selected.instance),"revision":selected.revision,"currentHash":encode_hex(&selected.hash),"id":owner.id()}),
    )?;
    let mut owner = owner.bind_current_authority(users::current::client(&mut channel)?, &check)?;
    let authority = encode_hex(&selected.instance);
    let journal = logs::Journal::open(
        Path::new(path),
        log_key,
        &selected.deployment,
        owner.id(),
        log_pages,
    );
    if let Err(code) = &journal {
        let _ = writeln!(io::stderr().lock(), "{code}");
    }
    let mut selectors = vec![services::administrator_selector(&authority, owner.id())];
    if mailbox {
        users::send(&mut channel, &json!({"state":"login-mailbox-required"}))?;
        let raw = read_frame_limited(&mut channel, 254)?;
        let value = std::str::from_utf8(&raw).map_err(|_| "account_mailbox_invalid")?;
        selectors.push(services::administrator_selector(&authority, value));
        owner.set_login_mailbox(Zeroizing::new(value.to_owned()))?;
    }
    let announcements = announcement_path
        .map(|path| Announcements::open(path, &deployment, super::announcement_key(&mut channel)?))
        .transpose()?;
    let registration = registration_path
        .map(|path| {
            RegistrationApprovals::open(
                path,
                &deployment,
                super::deployment_key(&mut channel, "registration-approval-key-required")?,
            )
        })
        .transpose()?;
    let user_inspection = user_directory
        .map(|(path, instance)| {
            let key = super::deployment_key(&mut channel, "user-directory-key-required")?;
            UserInspection::new(
                path.to_path_buf(),
                selected.deployment,
                instance,
                UserDirectoryKey::new(key)?,
                users::current::client(&mut channel)?,
            )
        })
        .transpose()?;
    let raw_plan = read_frame(&mut channel)?;
    let plan_hash = ekdys_peer::account::management::plan_hash(&raw_plan);
    let plan = Plan::parse(&raw_plan, &selected.deployment)?;
    let mut address = [0; 42];
    channel
        .read_exact(&mut address[..if password_only { 6 } else { 42 }])
        .map_err(input_error)?;
    let listener_address = std::net::SocketAddrV4::new(
        std::net::Ipv4Addr::new(address[0], address[1], address[2], address[3]),
        u16::from_be_bytes([address[4], address[5]]),
    );
    if password_only && !listener_address.ip().is_loopback() && !listener_address.ip().is_private()
    {
        return Err("peer_address_invalid");
    }
    let password_server = password_only
        .then(|| ekdys_peer::PasswordServer::read_local(&mut channel))
        .transpose()?;
    let pairing = (!password_only)
        .then(|| users::read_pairing(&mut channel, &address[6..38], SCOPE))
        .transpose()?;
    let idle = channel.idle_observer();
    let reading = Cell::new(false);
    let cancelled = || !reading.get() && !idle();
    let network = Control::new(started, &cancelled).with_deadline(deadline);
    let listener = Listener::bind(listener_address, &network)?;
    let expires = started + Duration::from_secs(u64::from(seconds));
    let actual = listener.local_addr()?;
    let accepted = usize::from(requests).max(32) * 2;
    let mut service = if let Some(server) = password_server {
        Service::supervised_management_password(listener, server, expires, &cancelled, accepted)?
    } else {
        let source = std::net::Ipv4Addr::new(address[38], address[39], address[40], address[41]);
        Service::supervised(
            listener,
            pairing.ok_or("management_arguments_invalid")?,
            expires,
            &cancelled,
        )?
        .restrict_source(source)?
    };
    users::send(
        &mut channel,
        &json!({"state":"management-ready","plan":encode_hex(&plan_hash),"address":actual.to_string(),"publication":plan.publication_hash()?.map(|hash|encode_hex(&hash))}),
    )?;
    let mut supervisor = Supervisor {
        process: None,
        service_failure: None,
        participant_id: owner.id().to_owned(),
        deployment: selected.deployment,
        plan,
        generation: 0,
        plan_changed: false,
        pending: None,
        last_maintenance: None,
        expires,
        journal: journal.ok(),
        // Leave at least half the configured budget for interactive administration.
        log_poll_ms: password_only
            .then(|| (2 * REQUEST_WINDOW.as_millis() as u64).div_ceil(u64::from(requests))),
        announcements,
        registration,
        native_update,
        managed_directory,
        user_inspection,
        password_management: password_only.then_some((
            actual,
            AdministratorService {
                authority,
                port: actual.port(),
                selectors,
            },
        )),
    };
    supervisor.record("supervisor-start", "completed", None);
    let result = (|| {
        let mut owner = Some(owner);
        let mut remaining = requests;
        let mut window = Instant::now();
        loop {
            if !password_only && remaining == 0 {
                break;
            }
            if supervisor
                .maintenance_wakeup()
                .is_some_and(|wake| Instant::now() >= wake)
            {
                supervisor.observe_service(None)?;
                let until = (Instant::now() + ekdys_peer::EXCHANGE_TIMEOUT).min(expires);
                channel.deadline = until;
                let current = owner.as_ref().ok_or("account_session_closed")?;
                supervisor.tick(&mut channel, &reading, &|| {
                    current.check_management_owner(&|| {
                        if Instant::now() >= until || cancelled() {
                            Err("management_deadline")
                        } else {
                            Ok(())
                        }
                    })
                })?;
            }
            // Reap an idle service even with no administrator connected. A wakeup
            // does not consume a request or interrupt an admitted conversation.
            service.set_conversation_wakeup(supervisor.next_wakeup());
            let outcome = ekdys_server::accounts::AdministratorOwner::serve_management_next(
                &mut owner,
                &mut service,
                |action, current| {
                    channel.deadline = (Instant::now() + ekdys_peer::EXCHANGE_TIMEOUT).min(expires);
                    supervisor.observe_service(None)?;
                    if matches!(action, Action::Participant(_)) {
                        let result = supervisor.execute(action, &mut channel, &reading, current);
                        if let Err(code) = result {
                            supervisor.record("participant", "failed", Some(code));
                        }
                        return result;
                    }
                    if password_only {
                        if window.elapsed() >= REQUEST_WINDOW {
                            remaining = requests;
                            window = Instant::now();
                        }
                        if remaining == 0 {
                            if matches!(action, Action::Logs(_)) {
                                let wait = REQUEST_WINDOW.saturating_sub(window.elapsed());
                                return Ok(
                                    json!({"state":"rejected","code":"management_rate_limited",
                                    "retryAfterMs":wait.as_millis() + 1}),
                                );
                            }
                            return Ok(
                                json!({"state":"rejected","code":"management_rate_limited"}),
                            );
                        }
                        remaining -= 1;
                    }
                    supervisor.execute_logged(action, &mut channel, &reading, current)
                },
            );
            if outcome == Err("peer_service_wakeup") {
                supervisor.observe_service(None)?;
                continue;
            }
            if !password_only {
                remaining -= 1;
            }
            if password_only
                && owner.is_some()
                && matches!(
                    outcome,
                    Err("account_unauthorized"
                        | "account_confirmation_invalid"
                        | "account_connection_invalid"
                        | "account_session_expired"
                        | "account_busy"
                        | "peer_payload_too_large"
                        | "peer_account_protocol"
                        | "peer_management_protocol"
                        | "peer_transport_failed"
                        | "peer_conversation_unknown"
                        | "account_management_unknown"
                        | "peer_deadline_exceeded")
                )
                && Instant::now() < expires
            {
                if let Err(code @ ("peer_conversation_unknown" | "account_management_unknown")) =
                    outcome
                {
                    supervisor.record("management-transport", "failed", Some(code));
                }
                continue;
            }
            if password_only
                && owner.is_some()
                && matches!(outcome, Err("peer_deadline_exceeded"))
                && Instant::now() >= expires
            {
                break;
            }
            outcome?;
        }
        Ok(())
    })();
    let network_closed = service.close();
    // Normal completion, disconnect and faults all retire the directly owned child.
    let closed = supervisor.close();
    if let Err(code) = network_closed {
        supervisor.record("listener-close", "failed", Some(code));
    }
    if let Err(code) = closed {
        supervisor.record("service-close", "failed", Some(code));
    }
    match result {
        Err(code) => supervisor.record("supervisor-stop", "failed", Some(code)),
        Ok(()) if network_closed.is_ok() && closed.is_ok() => {
            supervisor.record("supervisor-stop", "completed", None);
        }
        Ok(()) => {}
    }
    let journal_closed = supervisor
        .journal
        .as_ref()
        .map_or(Ok(()), logs::Journal::close);
    if network_closed.is_err() || closed.is_err() || journal_closed.is_err() {
        // Only fixed stage codes from these owners are emitted. Preserve
        // the initiating error alongside a separate shutdown failure.
        for (stage, outcome) in [
            ("request", result),
            ("listener", network_closed),
            ("child", closed),
            ("journal", journal_closed),
        ] {
            if let Err(code) = outcome {
                let _ = writeln!(io::stderr().lock(), "management_{stage} {code}");
            }
        }
    }
    match (result, network_closed, closed.and(journal_closed)) {
        (result, Ok(()), Ok(())) => result,
        (Err(code), _, _) if code.contains("unknown") => {
            Err("account_management_unknown_cleanup_failed")
        }
        _ => Err("management_cleanup_failed"),
    }
}
struct Supervisor {
    participant_id: String,
    process: Option<Process>,
    service_failure: Option<&'static str>,
    deployment: [u8; 32],
    plan: Plan,
    generation: u64,
    plan_changed: bool,
    pending: Option<maintenance::Pending>,
    last_maintenance: Option<Value>,
    expires: Instant,
    journal: Option<logs::Journal>,
    log_poll_ms: Option<u64>,
    announcements: Option<Announcements>,
    registration: Option<RegistrationApprovals>,
    native_update: Option<NativeUpdate>,
    managed_directory: bool,
    user_inspection: Option<UserInspection>,
    password_management: Option<(std::net::SocketAddrV4, AdministratorService)>,
}
impl Supervisor {
    fn next_wakeup(&self) -> Option<Instant> {
        let maintenance = self.maintenance_wakeup();
        if self.process.is_none() {
            return maintenance;
        }
        let review = Instant::now() + ekdys_peer::EXCHANGE_TIMEOUT;
        Some(maintenance.map_or(review, |due| due.min(review)))
    }

    // A failed read-only status exchange leaves the child stream unusable.
    // Never recover a submitted change here: its outcome may be unknown.
    fn observe_service(&mut self, probe_failure: Option<&'static str>) -> Result<(), &'static str> {
        let Some(child) = self.process.as_mut() else {
            return Ok(());
        };
        let Some(code) = child.failure_code(probe_failure)? else {
            return Ok(());
        };
        child.cleanup()?;
        self.process.take();
        self.service_failure = Some(code);
        self.invalidate_maintenance();
        self.record("service-exit", "failed", Some(code));
        Ok(())
    }

    fn directory(&self) -> Option<&UserInspection> {
        if self.managed_directory {
            self.process.as_ref()?.accounts.as_ref()
        } else {
            self.user_inspection.as_ref()
        }
    }

    fn execute_logged(
        &mut self,
        action: Action,
        channel: &mut Channel<'_>,
        reading: &Cell<bool>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        if let Action::Logs(page) = action {
            check()?;
            return Ok(match &self.journal {
                Some(journal) => {
                    let mut reply = journal.query(page, channel.deadline);
                    if reply["state"] == "logs" {
                        reply["pollAfterMs"] = self.log_poll_ms.into();
                    }
                    reply
                }
                None => json!({"state":"rejected","code":"management_log_unavailable"}),
            });
        }
        if let Action::ReviewLogCleanup(filter) = action {
            check()?;
            return Ok(match &mut self.journal {
                Some(journal) => journal.cleanup(&filter, None, channel.deadline, check),
                None => json!({"state":"rejected","code":"management_log_unavailable"}),
            });
        }
        let changing = action.changes_state();
        let name = logs::action_name(&action);
        let result = self.execute(action, channel, reading, check);
        if changing
            || result.is_err()
            || result.as_ref().is_ok_and(|receipt| {
                receipt["state"] == "rejected" || receipt["status"] == "rejected"
            })
        {
            let state = match &result {
                Err(_) => "failed",
                Ok(receipt)
                    if receipt["state"] == "rejected" || receipt["status"] == "rejected" =>
                {
                    "rejected"
                }
                Ok(receipt) if receipt["state"] == "partial" => "partial",
                _ => "completed",
            };
            // Keep plugin values and raw child output outside the diagnostic stream.
            let code = match &result {
                Err(code) => Some(*code),
                Ok(receipt) if state == "rejected" || state == "partial" => {
                    receipt["code"].as_str().filter(|code| {
                        matches!(
                            *code,
                            "management_log_changed"
                                | "management_log_unavailable"
                                | "management_log_cleanup_unknown"
                                | "management_plugin_changed"
                                | "management_application_missing"
                                | "management_already_running"
                                | "management_stop_required"
                                | "management_package_selection_mismatch"
                                | "management_native_update_unavailable"
                                | "management_service_stopped"
                                | "management_status_busy"
                                | "management_plan_mismatch"
                                | "maintenance_changed"
                                | "runtime_policy_changed"
                                | "account_busy"
                                | "announcement_busy"
                                | "registration_approval_busy"
                                | "registration_approval_changed"
                                | "registration_mail_sender_unavailable"
                                | "registration_mail_sender_changed"
                                | "registration_mail_sender_invalid"
                                | "registration_mail_sender_unverified"
                                | "registration_mail_template_changed"
                                | "storage_locked"
                                | "storage_revision_conflict"
                                | "storage_unavailable"
                                | "policy_denied"
                                | "permission_denied"
                                | "invalid_input"
                                | "management_plugin_command_invalid"
                                | "management_plugin_unavailable"
                        )
                    })
                }
                _ => None,
            };
            self.record(&name, state, code);
        }
        result
    }

    fn record(&mut self, action: &str, result: &str, code: Option<&str>) {
        if let Some(journal) = &mut self.journal {
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|t| u64::try_from(t.as_millis()).ok());
            let level = match result {
                "completed" => "info",
                "failed" => "error",
                _ => "warn",
            };
            let source = match action {
                "supervisor-start" | "supervisor-stop" => "supervisor",
                "management-transport" | "listener-close" => "transport",
                "start" | "stop" | "restart" | "status" | "participant" | "service-close"
                | "service-exit" => "service",
                _ => "management",
            };
            let code = code.filter(|code| {
                code.starts_with(|c: char| c.is_ascii_lowercase())
                    && code
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            });
            journal.record(json!({"source":source,"level":level,"code":code,"at":at,
                "action":action,"generation":self.generation,"result":result}));
        }
    }

    fn execute(
        &mut self,
        action: Action,
        channel: &mut Channel<'_>,
        reading: &Cell<bool>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        check()?;
        let deadline = channel.deadline;
        if self.pending.is_some()
            && matches!(
                action,
                Action::Start
                    | Action::Restart
                    | Action::Stop
                    | Action::PublishPackages(_)
                    | Action::PublishConfiguration(_)
                    | Action::SelectPlan(_)
            )
        {
            return Ok(json!({"state":"rejected","code":"maintenance_changed"}));
        }
        match action {
            Action::SelectPlan(expected) => {
                reading.set(true);
                users::send(
                    channel,
                    &json!({"state":"plan-required","hash":encode_hex(&expected)}),
                )?;
                let raw = read_frame(channel)?;
                reading.set(false);
                check()?;
                if ekdys_peer::account::management::plan_hash(&raw) != expected {
                    return Err("management_plan_mismatch");
                }
                let plan = Plan::parse(&raw, &self.deployment)?;
                if self.plan.serve.is_some() && plan.serve.is_none() {
                    return Ok(
                        json!({"state":"rejected","code":"management_package_selection_mismatch"}),
                    );
                }
                check()?;
                self.plan = plan;
                self.plan_changed = true;
                Ok(
                    json!({"state":"plan-selected","hash":encode_hex(&expected),"publication":self.plan.publication_hash()?.map(|hash|encode_hex(&hash))}),
                )
            }
            Action::Status => match self.status(deadline, check) {
                Err("management_status_busy") => {
                    Ok(json!({"state":"rejected","code":"management_status_busy"}))
                }
                Err(
                    code @ ("management_service_failed"
                    | "management_process_io"
                    | "current_unavailable"
                    | "current_rejected"
                    | "current_files_retired"
                    | "current_files_deadline"
                    | "management_output_invalid"
                    | "management_output_limit"),
                ) if self.process.is_some() => {
                    check()?;
                    self.observe_service(Some(code))?;
                    self.status(deadline, check)
                }
                result => result,
            },
            Action::ClearLogs(cleanup) => Ok(match &mut self.journal {
                Some(journal) => {
                    journal.cleanup(&cleanup.filter, Some(&cleanup.review), deadline, check)
                }
                None => json!({"state":"rejected","code":"management_log_unavailable"}),
            }),
            Action::CheckNativeUpdate | Action::ApplyNativeUpdate(_) => {
                let Some(update) = self.native_update.as_ref() else {
                    return Ok(
                        json!({"state":"rejected","code":"management_native_update_unavailable"}),
                    );
                };
                let selection = match action {
                    Action::ApplyNativeUpdate(selection) => Some(selection),
                    _ => None,
                };
                if selection.is_some() && (self.process.is_some() || self.pending.is_some()) {
                    return Ok(json!({"state":"rejected","code":"management_stop_required"}));
                }
                update.execute(selection, deadline, check)
            }
            Action::Stop | Action::Restart | Action::Start => {
                if action != Action::Start && self.service_failure.is_some() {
                    return Ok(json!({"state":"rejected","code":"management_service_stopped"}));
                }
                if action != Action::Stop && self.plan.serve.is_none() {
                    return Ok(json!({"state":"rejected","code":"management_application_missing"}));
                }
                if action == Action::Start && self.process.is_some() {
                    return Ok(json!({"state":"rejected","code":"management_already_running"}));
                }
                if action != Action::Start {
                    self.stop_service(channel, check)?;
                }
                if action != Action::Stop {
                    self.start(channel, reading, check)?;
                }
                check()?;
                self.status(deadline, check)
            }
            Action::PublishPackages(hash) | Action::PublishConfiguration(hash) => {
                let packages = matches!(action, Action::PublishPackages(_));
                if !packages && self.process.is_some() {
                    return Ok(json!({"state":"rejected","code":"management_stop_required"}));
                }
                let Some(publication) = self
                    .plan
                    .publication
                    .as_ref()
                    .filter(|p| p.is_packages() == packages)
                else {
                    return Ok(json!({"state":"rejected","code":"management_plan_unavailable"}));
                };
                if self.plan.publication_hash()? != Some(hash) {
                    return Ok(json!({"state":"rejected","code":"management_plan_mismatch"}));
                }
                let args: Vec<OsString> =
                    publication.arguments.iter().map(OsString::from).collect();
                if self.process.is_some() {
                    self.stop_service(channel, check)?;
                    check()?;
                }
                let mut child = Process::spawn(&args, deadline, check)?;
                let result = (|| {
                    activate_child(&mut child, channel, reading, check)?;
                    reading.set(true);
                    users::send(
                        channel,
                        &json!({"state":"publication-input-required","plan":encode_hex(&hash)}),
                    )?;
                    let input = read_frame(channel)?;
                    reading.set(false);
                    check()?;
                    child.write(&input, deadline, check)?;
                    child.end_input()?;
                    let receipt = child
                        .line(deadline, check)?
                        .ok_or("management_service_failed")?;
                    let prefix = if matches!(action, Action::PublishPackages(_)) {
                        "packages_published "
                    } else {
                        "configuration_published "
                    };
                    if !receipt.starts_with(prefix) {
                        return Err("management_output_invalid");
                    }
                    let published = receipt.trim_start_matches(prefix);
                    if parse_hex::<32>(published).is_none() {
                        return Err("management_output_invalid");
                    }
                    let current = child
                        .line(deadline, check)?
                        .ok_or("management_output_invalid")?;
                    let current = ekdys_core::parse_json(&current)
                        .map_err(|_| "management_output_invalid")?;
                    if current["state"] != "current-files" || child.line(deadline, check)?.is_some()
                    {
                        return Err("management_output_invalid");
                    }
                    users::send(channel, &current)?;
                    child.finish(deadline, check)?;
                    check()?;
                    Ok(json!({"state":"published","configurationHash":published}))
                })();
                let cleanup = child.cleanup();
                cleanup?;
                let result = result?;
                let publication = self
                    .plan
                    .publication
                    .take()
                    .ok_or("management_plan_unavailable")?;
                self.plan.serve = publication.serve;
                Ok(result)
            }
            Action::Registration(change) => {
                let Some(owner) = &self.registration else {
                    return Ok(
                        json!({"state":"rejected","code":"registration_approvals_unavailable"}),
                    );
                };
                match owner.change(change, check) {
                    Err("account_busy") => {
                        Ok(json!({"state":"rejected","code":"registration_approval_busy"}))
                    }
                    result => result,
                }
            }
            Action::Maintenance(command) => self.maintenance(command, check),
            Action::Announcement(change) => {
                if let ekdys_peer::account::announcement::Change::Remove { id } = &change
                    && self.protects_rule(id)
                {
                    return Ok(json!({"state":"rejected","code":"maintenance_rule_in_use"}));
                }
                if let ekdys_peer::account::announcement::Change::Create {
                    recipients: Some(ids),
                    ..
                } = &change
                {
                    let available = self
                        .directory()
                        .and_then(|directory| directory.recipients_enabled(ids, check).ok())
                        .unwrap_or(false);
                    check()?;
                    if !available {
                        return Ok(
                            json!({"state":"rejected","code":"announcement_recipient_unavailable"}),
                        );
                    }
                }
                let Some(owner) = &self.announcements else {
                    return Ok(json!({"state":"rejected","code":"announcement_unavailable"}));
                };
                match owner.change(change, check) {
                    Err("account_busy") => {
                        Ok(json!({"state":"rejected","code":"announcement_busy"}))
                    }
                    result => result,
                }
            }
            Action::NetworkPolicy(change) => {
                let Some(directory) = self.directory() else {
                    return Ok(json!({"state":"rejected","code":"user_directory_unavailable"}));
                };
                match directory.network_policy(&change, check) {
                    Err(code @ ("network_policy_changed" | "account_busy")) => {
                        Ok(json!({"state":"rejected","code":code}))
                    }
                    result => result,
                }
            }
            Action::FileTransferPolicy(action) => {
                let Some(directory) = self.directory() else {
                    return Ok(json!({"state":"rejected","code":"user_directory_unavailable"}));
                };
                match directory.transfer_policy(&action, check) {
                    Err(code @ ("file_transfer_policy_changed" | "account_busy")) => {
                        Ok(json!({"state":"rejected","code":code}))
                    }
                    result => result,
                }
            }
            Action::RuntimePolicy(action) => {
                let Some(directory) = self.directory() else {
                    return Ok(json!({"state":"rejected","code":"user_directory_unavailable"}));
                };
                match directory.manage_runtime_policy(&action, check) {
                    Err(code @ ("runtime_policy_changed" | "account_busy")) => {
                        Ok(json!({"state":"rejected","code":code}))
                    }
                    result => result,
                }
            }
            Action::ProfileModeration(action) => {
                let Some(directory) = self.directory() else {
                    return Ok(json!({"state":"rejected","code":"user_directory_unavailable"}));
                };
                match directory.moderate(&action, check) {
                    Err(
                        code @ ("profile_submission_changed"
                        | "profile_policy_changed"
                        | "account_busy"),
                    ) => Ok(json!({"state":"rejected","code":code})),
                    result => result,
                }
            }
            Action::UserDetails { user } => {
                let Some(directory) = self.directory() else {
                    return Ok(json!({"state":"rejected","code":"user_directory_unavailable"}));
                };
                let mut details = directory.user_details(&user, check)?;
                // Only the managed child shares this independently selected directory instance.
                if details.get("enabled").is_some()
                    && self.managed_directory
                    && let Some(child) = self.process.as_mut()
                {
                    child.write(
                        format!("account-connections {user}\n").as_bytes(),
                        deadline,
                        check,
                    )?;
                    let line = child
                        .line(deadline, check)?
                        .ok_or("management_service_failed")?;
                    #[derive(serde::Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct Snapshot {
                        user: String,
                        connections: ekdys_server::accounts::users::ConnectionSnapshot,
                    }
                    let snapshot: Snapshot =
                        serde_json::from_str(&line).map_err(|_| "management_output_invalid")?;
                    if snapshot.user != user
                        || snapshot.connections.addresses.len()
                            != snapshot
                                .connections
                                .count
                                .min(ekdys_server::accounts::users::Connections::MAX_REPORTED)
                    {
                        return Err("management_output_invalid");
                    }
                    // Account deletion can finish while the child observes its sockets.
                    details = self
                        .directory()
                        .ok_or("user_directory_unavailable")?
                        .user_details(&user, check)?;
                    if let Some(connections) = details.get_mut("connections") {
                        *connections = json!(snapshot.connections);
                    }
                }
                check()?;
                Ok(details)
            }
            Action::Users(page) => {
                let result = self
                    .directory()
                    .and_then(|directory| directory.list(&page, check).ok());
                check()?;
                Ok(result.unwrap_or_else(
                    || json!({"state":"rejected","code":"user_directory_unavailable"}),
                ))
            }
            Action::OpenStorage => {
                #[cfg(feature = "sqlcipher")]
                if let Some(child) = self.process.as_mut() {
                    return open_storage(child, channel, reading, check);
                }
                let code = if cfg!(feature = "sqlcipher") {
                    "management_service_stopped"
                } else {
                    "storage_unavailable"
                };
                Ok(json!({"state":"rejected","code":code}))
            }
            Action::Participant(request) => self.participate(request, deadline, check),
            Action::Plugin(command) => {
                let Some(child) = self.process.as_mut() else {
                    return Ok(json!({"state":"rejected","code":"management_service_stopped"}));
                };
                let operator = self
                    .plan
                    .serve
                    .as_ref()
                    .filter(|args| {
                        !self.plan_changed
                            && args.first().is_some_and(|flag| flag == "--plugin-account")
                    })
                    .map(|_| self.participant_id.as_str());
                child.write(command.control_line(operator)?.as_bytes(), deadline, check)?;
                let receipt = child
                    .line(deadline, check)?
                    .ok_or("management_service_failed")?;
                if let Some(code) = receipt.strip_prefix("control_rejected ") {
                    return Ok(json!({"state":"rejected","code":code}));
                }
                let response =
                    ekdys_core::parse_json(&receipt).map_err(|_| "management_output_invalid")?;
                if response["status"] == "unknown" {
                    return Err("management_plugin_unknown");
                }
                if response["kind"] != "data_result" {
                    return Err("management_output_invalid");
                }
                Ok(response)
            }
            Action::PluginStorage(storage) => self.plugin_storage(&storage, deadline, check),
            Action::PluginLogo(target) => {
                if target.generation != self.generation {
                    return Ok(json!({"state":"rejected", "code":"management_plugin_changed"}));
                }
                check()?;
                let response = self.plan.logo(&target)?;
                check()?;
                Ok(response)
            }
            Action::ReviewPlugin(target) => self.review_plugin(&target, deadline, check),
            Action::ConfigurePlugin(change) => {
                self.configure_plugin(change, channel, reading, check)
            }
            _ => self.control(&action, channel, reading, check),
        }
    }

    fn participate(
        &mut self,
        request: ekdys_peer::account::management::Participant,
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        use ekdys_peer::account::management::Participant;
        let denied = || json!({"state":"denied"});
        let Some(child) = self.process.as_mut() else {
            return Ok(denied());
        };
        let Some(args) = self.plan.serve.as_ref().filter(|args| {
            !self.plan_changed && args.first().is_some_and(|s| s == "--plugin-account")
        }) else {
            return Ok(denied());
        };
        let selected = args.get(4).ok_or("management_plan_invalid")?;
        let (generation, value, attachment) = match request {
            Participant::Open {
                package,
                background,
            } => {
                return Ok(if &package != selected {
                    json!({"state":"package-not-selected"})
                } else if background && !child.plugin_background {
                    denied()
                } else {
                    json!({"state":"opened","generation":self.generation})
                });
            }
            Participant::Call {
                package,
                generation,
                value,
                attachment,
            } if &package == selected => (generation, value, attachment),
            _ => return Ok(denied()),
        };
        if generation != self.generation {
            return Ok(denied());
        }
        // The inherited operator stream has one owner; neither source nor route is plugin input.
        let mut frame =
            Zeroizing::new(format!("account-input {}\n", self.participant_id).into_bytes());

        frame.extend_from_slice(&(value.len() as u16).to_be_bytes());
        frame.extend_from_slice(value.as_bytes());

        child.write(&frame, deadline, check)?;
        let raw = child
            .line(deadline, check)?
            .ok_or("management_service_failed")?;
        if raw.starts_with("control_rejected ") {
            return Ok(json!({"state":"rejected"}));
        }
        let reply = ekdys_core::parse_json(&raw).map_err(|_| "management_output_invalid")?;
        if reply["kind"] != "data_result" {
            return Err("management_output_invalid");
        }
        match reply["status"].as_str() {
            Some(state @ ("read" | "committed")) => {
                let value = reply["value"].as_str().unwrap_or("");
                if value.len()
                    > ekdys_peer::account::plugins::reply_limit(attachment, state == "read")
                {
                    if state == "read" {
                        return Ok(json!({"state":"rejected"}));
                    }
                    return Err("account_plugin_call_unknown");
                }
                Ok(json!({"state":state,"value":value}))
            }
            Some("rejected") => Ok(json!({"state":"rejected"})),
            _ => Err("account_plugin_call_unknown"),
        }
    }

    fn control(
        &mut self,
        action: &Action,
        channel: &mut Channel<'_>,
        reading: &Cell<bool>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let deadline = channel.deadline;
        let Some(child) = self.process.as_mut() else {
            return Ok(json!({"state":"rejected","code":"management_service_stopped"}));
        };
        let command = action.command().ok_or("management_action_invalid")?;
        child.write(format!("{command}\n").as_bytes(), deadline, check)?;
        // Explicit permission prompts and encrypted publication
        // proposals stay on the trusted deployment channel.
        for _ in 0..4 {
            let reply = child
                .line(deadline, check)?
                .ok_or("management_service_failed")?;
            check()?;
            if reply.as_str() == "control_ok" {
                return Ok(json!({"state":"completed"}));
            }
            if let Some(code) = reply.strip_prefix("control_rejected ") {
                return Ok(json!({"state":"rejected","code":code}));
            }
            if !(reply.starts_with("consent ")
                || reply.starts_with("authorization_state_prepared "))
            {
                return Err("management_output_invalid");
            }
            reading.set(true);
            users::send(
                channel,
                &json!({"state":"management-confirmation","action":action,"message":reply.as_str()}),
            )?;
            let input = read_frame(channel)?;
            reading.set(false);
            check()?;
            child.write(&input, deadline, check)?;
        }
        Err("management_confirmation_limit")
    }

    fn status(
        &mut self,
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let (plugins, resources) = if let Some(child) = self.process.as_mut() {
            child.write(b"status\n", deadline, check)?;
            let line = child
                .line(deadline, check)?
                .ok_or("management_service_failed")?;
            if let Some(code) = line.strip_prefix("control_rejected ") {
                return Err(match code {
                    "current_files_busy" | "control_cancelled" | "control_deadline" => {
                        "management_status_busy"
                    }
                    "current_unavailable" => "current_unavailable",
                    "current_rejected" => "current_rejected",
                    "current_files_retired" => "current_files_retired",
                    "current_files_deadline" => "current_files_deadline",
                    _ => "management_output_invalid",
                });
            }
            let plugins = ekdys_core::parse_json(&line).map_err(|_| "management_output_invalid")?;
            if !plugins.is_object() {
                return Err("management_output_invalid");
            }
            (Some(plugins), child.resources(deadline))
        } else {
            (None, None)
        };
        let mut receipt = json!({
            "state": if plugins.is_some() { "ready" } else { "stopped" },
            "generation": self.generation,
            "plugins": plugins,
            "packageSelection": PackageSelection::read(self.plan.serve.as_deref()).ok(),
            "resources": resources,
        });
        if let Some(code) = self.service_failure {
            receipt["serviceFailure"] = code.into();
        }
        if self.announcements.is_some() {
            receipt["announcements"] = true.into();
        }
        if self.announcements.is_some() && self.directory().is_some() {
            receipt["maintenancePending"] = self.pending.is_some().into();
        }
        if self.registration.is_some() {
            receipt["registrationApprovals"] = true.into();
        }
        if self.native_update.is_some() {
            receipt["nativeUpdate"] = true.into();
        }
        if self.directory().is_some() {
            receipt["userDirectory"] = true.into();
        }
        if let Some(publication) = self.plan.publication.as_ref().filter(|p| p.is_packages())
            && let Ok(target) = PackageSelection::read(publication.serve.as_deref())
            && let Some(hash) = self.plan.publication_hash()?
        {
            receipt["packagePublication"] = encode_hex(&hash).into();
            receipt["packageTarget"] =
                serde_json::to_value(target).map_err(|_| "management_output_invalid")?;
        }
        Ok(receipt)
    }

    fn stop_service(
        &mut self,
        channel: &mut Channel<'_>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if let Some(child) = self.process.as_mut() {
            let receipts = child.stop(channel.deadline, check)?;
            if let Some(receipt) = receipts.account {
                if !self.plan_changed {
                    self.plan.follow_account_directory(&receipt);
                }
                users::send(channel, &receipt)
                    .map_err(|_| "account_directory_selection_unknown")?;
            }
            if let Some(receipt) = receipts.control {
                if !self.plan_changed {
                    self.plan.follow_authorization(&receipt);
                }
                users::send(channel, &receipt)?;
            }
        }
        self.process.take();
        users::send(
            channel,
            &json!({"state":"stopped","generation":self.generation}),
        )?;
        Ok(())
    }

    fn start(
        &mut self,
        channel: &mut Channel<'_>,
        reading: &Cell<bool>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let next = self
            .generation
            .checked_add(1)
            .ok_or("management_generation_exhausted")?;
        let args: Vec<OsString> = self
            .plan
            .serve
            .as_ref()
            .ok_or("management_application_missing")?
            .iter()
            .map(OsString::from)
            .collect();
        let child = if let Some(update) = &self.native_update {
            ekdys_update::with_installed_server(&update.prefix, &update.key, check, |executable| {
                Process::spawn_at(executable, &args, channel.deadline, check)
            })?
        } else {
            Process::spawn(&args, channel.deadline, check)?
        };
        self.process = Some(child);
        let child = self.process.as_mut().ok_or("management_service_stopped")?;
        let account = users::plugin_application::split(&args)?;
        let registration = account
            .map(|(account, _)| users::plugin_application::registration_enabled(account))
            .transpose()?
            .unwrap_or(false);
        let publishes_services = account
            .map(|(account, _)| users::plugin_application::publishes_services(account))
            .transpose()?
            .unwrap_or(false);
        if let Some((selected, _)) = account {
            let inspection = self
                .managed_directory
                .then(|| (Path::new(&selected[0]), self.deployment));
            activate_account(child, channel, reading, check, registration, inspection)?;
        }
        if publishes_services {
            let administrator = self
                .password_management
                .as_ref()
                .map(|(_, route)| route.clone());
            let payload = serde_json::to_vec(&Services {
                administrator,
                ..Services::default()
            })
            .map_err(|_| "management_output_invalid")?;
            child.write(
                &(payload.len() as u32).to_be_bytes(),
                channel.deadline,
                check,
            )?;
            child.write(&payload, channel.deadline, check)?;
        }
        activate_child(child, channel, reading, check)?;
        let mut account_ready = false;
        for _ in 0..32 {
            let line = child
                .line(channel.deadline, check)?
                .ok_or("management_service_failed")?;
            if let Some(port) = line.strip_prefix("ready localhost:") {
                if account.is_some() != account_ready
                    || port.parse::<u16>().ok().is_none_or(|port| port == 0)
                {
                    return Err("management_output_invalid");
                }
                if child.exit_status()?.is_some() {
                    return Err("management_service_failed");
                }
                check()?;
                self.generation = next;
                self.service_failure = None;
                self.plan_changed = false;
                return Ok(());
            }
            if account.is_some() && !account_ready && line.starts_with('{') {
                let offer =
                    ekdys_core::parse_json(&line).map_err(|_| "management_output_invalid")?;
                let address = |field: &str| {
                    offer[field]
                        .as_str()
                        .and_then(|value| value.parse::<std::net::SocketAddrV4>().ok())
                        .filter(|address| address.port() != 0)
                };
                let login = address("address").ok_or("management_output_invalid")?;
                let instance = offer["instance"]
                    .as_str()
                    .and_then(parse_hex::<32>)
                    .filter(|value| *value != [0; 32])
                    .ok_or("management_output_invalid")?;
                let registration_port = address("registrationAddress");
                if offer["state"] != "account-plugins-ready"
                    || (publishes_services
                        && self
                            .password_management
                            .as_ref()
                            .is_some_and(|(address, _)| address.ip() != login.ip()))
                    || registration != offer.get("registrationAddress").is_some()
                    || (registration
                        && registration_port.is_none_or(|address| {
                            address.ip() != login.ip() || address.port() == login.port()
                        }))
                {
                    return Err("management_output_invalid");
                }
                child.plugin_background = offer["background"]
                    .as_bool()
                    .ok_or("management_output_invalid")?;
                if registration {
                    child.expect_account_directory(instance);
                }
                users::send(channel, &offer)?;
                account_ready = true;
                continue;
            }
            let reply = line.as_str() == "authorization_key_required"
                || line.starts_with("control_challenge ")
                || line.starts_with("startup_provider_request ")
                || line.starts_with("consent ");
            if !reply
                && !matches!(
                    line.as_str(),
                    "control_authenticated" | "startup_provider_required"
                )
            {
                return Err("management_output_invalid");
            }
            reading.set(reply);
            users::send(
                channel,
                &json!({"state":"startup","generation":next,"message":line.as_str(),"replyRequired":reply}),
            )?;
            if reply {
                let input = read_frame(channel)?;
                reading.set(false);
                check()?;
                child.write(&input, channel.deadline, check)?;
            }
        }
        Err("management_startup_limit")
    }
    fn close(&mut self) -> Result<(), &'static str> {
        let Some(child) = self.process.as_mut() else {
            return Ok(());
        };
        let stopped = child.stop(Instant::now() + Duration::from_secs(3), &|| Ok(()));
        let cleanup = child.cleanup();
        self.process.take();
        cleanup.and(stopped.map(|_| ()))
    }
}

#[cfg(feature = "sqlcipher")]
fn open_storage(
    child: &mut Process,
    channel: &mut Channel<'_>,
    reading: &Cell<bool>,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<Value, &'static str> {
    use ekdys_server::bootstrap::provider::{REQUEST_BYTES, RESPONSE_BYTES};

    let deadline = channel.deadline;
    child.write(b"open storage\n", deadline, check)?;
    let prompt = child
        .line(deadline, check)?
        .ok_or("management_service_failed")?;
    if let Some(code) = prompt.strip_prefix("control_rejected ") {
        return Ok(json!({"state":"rejected","code":code}));
    }
    let (request, size) = match prompt.as_str() {
        "storage_root_required" => (None, 32),
        "storage_provider_required" => {
            let line = child
                .line(deadline, check)?
                .ok_or("management_service_failed")?;
            let encoded = line
                .strip_prefix("startup_provider_request ")
                .filter(|value| parse_hex::<REQUEST_BYTES>(value).is_some())
                .ok_or("management_output_invalid")?;
            (Some(encoded.to_owned()), RESPONSE_BYTES)
        }
        _ => return Err("management_output_invalid"),
    };
    reading.set(true);
    users::send(
        channel,
        &json!({"state":"storage-key-required","request":request}),
    )?;
    let input = read_frame_limited(channel, size)?;
    reading.set(false);
    if input.len() != size {
        return Err("management_storage_key_invalid");
    }
    check()?;
    child.write(&input, deadline, check)?;
    let reply = child
        .line(deadline, check)?
        .ok_or("management_service_failed")?;
    check()?;
    if reply.as_str() == "control_ok" {
        Ok(json!({"state":"completed"}))
    } else if let Some(code) = reply.strip_prefix("control_rejected ") {
        Ok(json!({"state":"rejected","code":code}))
    } else {
        Err("management_output_invalid")
    }
}

/// The deployment controller independently selects the directory and TLS admission.
fn activate_account(
    child: &mut Process,
    channel: &mut Channel<'_>,
    reading: &Cell<bool>,
    check: &dyn Fn() -> Result<(), &'static str>,
    registration: bool,
    inspection: Option<(&Path, [u8; 32])>,
) -> Result<(), &'static str> {
    reading.set(true);
    users::send(channel, &json!({"state":"plugin-account-key-required"}))?;
    let key = read_frame_limited(channel, 32)?;
    reading.set(false);
    if key.len() != 32 {
        return Err("management_input_invalid");
    }
    child.write(&key, channel.deadline, check)?;
    let line = child
        .line(channel.deadline, check)?
        .ok_or("management_service_failed")?;
    let mut offer = ekdys_core::parse_json(&line).map_err(|_| "management_output_invalid")?;
    if offer["state"] != "activation-required"
        || offer["instance"]
            .as_str()
            .and_then(parse_hex::<32>)
            .is_none()
        || offer["currentHash"]
            .as_str()
            .and_then(parse_hex::<32>)
            .is_none()
        || !offer["currentRevision"].is_u64()
    {
        return Err("management_output_invalid");
    }
    offer["owner"] = "plugin-account".into();
    reading.set(true);
    users::send(channel, &offer)?;
    let material = read_frame(channel)?;
    reading.set(false);
    if let Some((path, deployment)) = inspection {
        // Use the same independently supplied current verifier as the selected account owner.
        // Its check binds the live instance and directory snapshot before every operation.
        let instance = offer["instance"]
            .as_str()
            .and_then(parse_hex::<32>)
            .ok_or("management_output_invalid")?;
        child.accounts = Some(UserInspection::new(
            path.to_owned(),
            deployment,
            instance,
            UserDirectoryKey::new(Zeroizing::new(
                key.as_slice()
                    .try_into()
                    .map_err(|_| "management_input_invalid")?,
            ))?,
            ekdys_peer::current::Client::read_local(&mut material.as_slice())?,
        )?);
    }
    child.write(&material, channel.deadline, check)?;
    if registration {
        activate_registration_mail(child, channel, reading, check)?;
    }
    Ok(())
}

fn activate_registration_mail(
    child: &mut Process,
    channel: &mut Channel<'_>,
    reading: &Cell<bool>,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let mut receive = || -> Result<Value, &'static str> {
        let raw = child
            .line(channel.deadline, check)?
            .ok_or("management_service_failed")?;
        ekdys_core::parse_json(&raw).map_err(|_| "management_output_invalid")
    };
    let offer = receive()?;
    if offer != json!({"state":"registration-approval-key-required"}) {
        return Err("management_output_invalid");
    }
    reading.set(true);
    users::send(channel, &offer)?;
    let keys = read_frame_limited(channel, 64)?;
    reading.set(false);
    if keys.len() != 64 {
        return Err("management_input_invalid");
    }
    child.write(&keys, channel.deadline, check)?;
    let raw = child
        .line(channel.deadline, check)?
        .ok_or("management_service_failed")?;
    let offer = ekdys_core::parse_json(&raw).map_err(|_| "management_output_invalid")?;
    if offer["state"] != "activation-required"
        || offer["owner"] != "mail"
        || ["instance", "currentHash", "recordHash"]
            .iter()
            .any(|field| {
                offer[*field]
                    .as_str()
                    .and_then(parse_hex::<32>)
                    .is_none_or(|hash| hash == [0; 32])
            })
        || !offer["currentRevision"].is_u64()
    {
        return Err("management_output_invalid");
    }
    reading.set(true);
    users::send(channel, &offer)?;
    let material = read_frame(channel)?;
    reading.set(false);
    child.write(&material, channel.deadline, check)
}

/// Each new child opens its own exact deployment selection; the independent
/// controller must activate it before any original startup or publication input.
fn activate_child(
    child: &mut Process,
    channel: &mut Channel<'_>,
    reading: &Cell<bool>,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    reading.set(true);
    users::send(channel, &json!({"state":"control-manifest-required"}))?;
    let manifest = read_frame_limited(channel, ekdys_server::current::files::MAX_MANIFEST_BYTES)?;
    reading.set(false);
    check()?;
    child.write(
        &(manifest.len() as u32).to_be_bytes(),
        channel.deadline,
        check,
    )?;
    child.write(&manifest, channel.deadline, check)?;
    let activation = child
        .line(channel.deadline, check)?
        .ok_or("management_service_failed")?;
    let activation =
        ekdys_core::parse_json(&activation).map_err(|_| "management_output_invalid")?;
    if activation["state"] != "activation-required" || activation["owner"] != "control-files" {
        return Err("management_output_invalid");
    }
    reading.set(true);
    users::send(channel, &activation)?;
    let input = read_frame(channel)?;
    reading.set(false);
    check()?;
    child.write(&input, channel.deadline, check)
}
