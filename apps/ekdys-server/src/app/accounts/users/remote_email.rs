//! Deployable mailbox service, selected only through the verified supervisor channel.
use super::*;
use ekdys_core::encoding::parse_hex;
use ekdys_peer::{
    ClientAdmission, Control, Listener, PasswordServer, Service,
    account::{email, live, services},
};
use ekdys_server::accounts::{
    mail::VerificationMailer,
    mail::configuration::{ConfiguredMailer, MailConfigurationKey},
    registration::RegistrationApprovals,
    users::{PasswordChangePhase, email_workflow_rejected, password_workflow_rejected},
    verification::EmailChallenges,
};
use nix::sys::socket::{Shutdown, shutdown};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    os::fd::AsRawFd,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

pub(super) struct MailboxConfig<'a> {
    mail: &'a Path,
    hash: &'a str,
    roots: &'a Path,
    approvals: &'a Path,
}

impl<'a> MailboxConfig<'a> {
    pub(super) fn parse(
        mail: &'a OsString,
        hash: &'a OsString,
        roots: &'a OsString,
        approvals: &'a OsString,
    ) -> Result<Self, &'static str> {
        let hash = text(hash)?;
        if parse_hex::<32>(hash).is_none() {
            return Err("account_input_invalid");
        }
        let [mail, roots, approvals] = [Path::new(mail), Path::new(roots), Path::new(approvals)];
        if [mail, roots, approvals]
            .iter()
            .any(|path| !path.is_absolute())
        {
            return Err("account_input_invalid");
        }
        Ok(Self {
            mail,
            hash,
            roots,
            approvals,
        })
    }

    pub(super) fn open(
        &self,
        deployment: &str,
        channel: &mut Channel<'_>,
        initial: &MailControl<'_>,
    ) -> Result<(Arc<RegistrationApprovals>, VerificationMailer), &'static str> {
        let roots = super::super::mail::read_roots(self.roots)?;
        let approvals = Arc::new(RegistrationApprovals::open(
            self.approvals,
            deployment,
            super::super::deployment_key(channel, "registration-approval-key-required")?,
        )?);
        let mut root = Zeroizing::new([0; 32]);
        channel.read_exact(&mut *root).map_err(input_error)?;
        let mut mailer = ConfiguredMailer::open(
            self.mail,
            deployment,
            self.hash,
            MailConfigurationKey::new(root)?,
            &roots,
            &|| initial.check().map_err(|_| "account_deadline_exceeded"),
        )?;
        let selected = mailer.current_selection(initial)?;
        send(
            channel,
            &serde_json::json!({
                "state":"activation-required", "owner":"mail",
                "instance":encode_hex(&selected.instance), "recordHash":self.hash,
                "currentRevision":selected.revision, "currentHash":encode_hex(&selected.hash),
            }),
        )?;
        mailer.bind_current_authority(current::client(channel)?, initial)?;
        let mailer = mailer.into_managed_mailer(Arc::clone(&approvals), self.roots, initial)?;
        Ok((approvals, mailer))
    }
}

pub(super) struct RegistrationEndpoint {
    pub(super) listener: Listener,
    pub(super) approvals: Arc<RegistrationApprovals>,
    pub(super) mailer: VerificationMailer,
    pub(super) challenges: EmailChallenges,
}

impl RegistrationEndpoint {
    pub(super) fn serve(
        mut self,
        directory: &Mutex<UserDirectory>,
        transport: PasswordServer,
        control: &MailControl<'_>,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), &'static str> {
        let deadline = control.deadline();
        let mut service = Service::supervised_registration(
            self.listener,
            transport,
            deadline,
            stopped,
            Service::MAX_DEPLOYMENT_ACCEPTED,
        )?;
        let result = (|| {
            for _ in 0..256 {
                if stopped() || Instant::now() >= deadline {
                    break;
                }
                let result = UserDirectory::serve_shared_registration(
                    directory,
                    &mut service,
                    &mut self.challenges,
                    &self.mailer,
                    &self.approvals,
                    control,
                    |_, _| Ok(()),
                );
                match result {
                    Ok(()) => (),
                    Err(code) if listener_stopped(code, deadline, stopped) => break,
                    Err("peer_admission_exhausted") => break,
                    Err(code) if email_workflow_rejected(code) => {
                        let mut owner = directory.lock().map_err(|_| "user_directory_retired")?;
                        if stopped() || Instant::now() >= deadline {
                            break;
                        }
                        match owner.current_selection(control) {
                            Err(code) if listener_stopped(code, deadline, stopped) => break,
                            result => {
                                result?;
                            }
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        })();
        close_listener(&mut service, result)
    }
}

fn address(bytes: &[u8; 6]) -> SocketAddrV4 {
    SocketAddrV4::new(
        Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]),
        u16::from_be_bytes([bytes[4], bytes[5]]),
    )
}

fn login(
    directory: &Mutex<UserDirectory>,
    listener: &Listener,
    transport: &PasswordServer,
    control: &MailControl<'_>,
    stopped: &dyn Fn() -> bool,
    supervisor: std::os::fd::BorrowedFd<'_>,
    reserved: &AtomicUsize,
) -> Result<(), &'static str> {
    let deadline = control.deadline();
    while reserved.fetch_add(1, Ordering::Relaxed) < Service::MAX_ACCEPTED {
        if stopped() || Instant::now() >= deadline {
            return Ok(());
        }
        let lifetime = live::Lifetime::new(Instant::now());
        lifetime.cap(deadline);
        lifetime.wait();
        let network = Control::for_live(&lifetime, stopped).with_idle_wakeup(supervisor);
        match UserDirectory::serve_shared_password_session(
            directory,
            listener,
            transport.clone(),
            &network,
            control,
        ) {
            Ok(()) => (),
            Err(code) if listener_stopped(code, deadline, stopped) => return Ok(()),
            Err(code) if password_workflow_rejected(code) => (),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn listener_stopped(code: &str, deadline: Instant, stopped: &dyn Fn() -> bool) -> bool {
    match code {
        "peer_deadline_exceeded" | "account_email_expired" => Instant::now() >= deadline,
        "peer_cancelled"
        | "account_email_cancelled"
        | "current_unavailable"
        | "user_directory_retired" => stopped(),
        "user_directory_cancelled_or_expired" => Instant::now() >= deadline || stopped(),
        _ => false,
    }
}

fn close_listener(
    service: &mut Service<'_>,
    result: Result<(), &'static str>,
) -> Result<(), &'static str> {
    match (result, service.close()) {
        (result, Ok(())) => result,
        (Err(error), Err(_)) if error.contains("unknown") => Err("account_unknown_cleanup_failed"),
        (_, Err(_)) => Err("account_cleanup_failed"),
    }
}

pub(super) fn command(args: &[OsString]) -> Result<(), &'static str> {
    let [
        mode,
        users,
        deployment,
        hash,
        mail,
        mail_hash,
        roots,
        approvals,
        budget @ ..,
    ] = args
    else {
        return Err("account_input_invalid");
    };
    let registration = mode == "--serve-registration";
    let (budget, with_login, publish_services) = match budget {
        [_, _, flag] if registration && flag == "--login" => (&budget[..2], true, false),
        [_, _, login, publish]
            if registration && login == "--login" && publish == "--publish-services" =>
        {
            (&budget[..2], true, true)
        }
        budget => (budget, false, false),
    };
    let (workflows, lifetime) = match budget {
        [] => (1, email::LIFETIME),
        [workflows, seconds] => {
            let parse = |value: &OsString, maximum| {
                let value = text(value)?;
                let number = value.parse::<u64>().map_err(|_| "account_input_invalid")?;
                if number == 0 || number > maximum || number.to_string() != value {
                    return Err("account_input_invalid");
                }
                Ok(number)
            };
            (
                parse(workflows, 256)?,
                Duration::from_secs(parse(
                    seconds,
                    if registration && !with_login {
                        1800
                    } else {
                        live::LIFETIME.as_secs()
                    },
                )?),
            )
        }
        _ => return Err("account_input_invalid"),
    };
    let (deployment, hash) = (text(deployment)?, text(hash)?);
    if [deployment, hash]
        .iter()
        .any(|s| parse_hex::<32>(s).is_none())
    {
        return Err("account_input_invalid");
    }
    let config = MailboxConfig::parse(mail, mail_hash, roots, approvals)?;
    let input = io::stdin();
    let mut channel = Channel::new(input.as_fd())?;
    let cancelled = AtomicBool::new(false);
    let initial = MailControl::new(channel.deadline, &cancelled);
    let mut root = Zeroizing::new([0; 32]);
    channel.read_exact(&mut *root).map_err(input_error)?;
    let mut directory = Mutex::new(UserDirectory::open(
        Path::new(users),
        deployment,
        hash,
        UserDirectoryKey::new(root)?,
        &initial,
    )?);
    let result = (|| {
        let owner = directory.get_mut().map_err(|_| "user_directory_retired")?;
        current::bind(owner, &mut channel, &initial)?;
        let (approvals, mailer) = config.open(deployment, &mut channel, &initial)?;
        let mut header = [0; 42];
        channel
            .read_exact(&mut header[..if registration { 6 } else { 42 }])
            .map_err(input_error)?;
        let registration_address = address(header[..6].try_into().expect("listener header"));
        let registration_tls = registration
            .then(|| ekdys_peer::PasswordServer::read_local(&mut channel))
            .transpose()?;
        let pairing = (!registration)
            .then(|| read_pairing(&mut channel, &header[6..38], email::SCOPE))
            .transpose()?;
        let mut clients = Vec::new();
        if !registration {
            let source = std::net::Ipv4Addr::new(header[38], header[39], header[40], header[41]);
            clients.push(ClientAdmission::new(
                source,
                header[6..38].try_into().unwrap(),
            )?);
        }
        if !registration && !budget.is_empty() {
            let mut count = [0];
            channel.read_exact(&mut count).map_err(input_error)?;
            if count[0] > 31 {
                return Err("peer_admission_limit_invalid");
            }
            for _ in 0..count[0] {
                let mut entry = [0; 36];
                channel.read_exact(&mut entry).map_err(input_error)?;
                clients.push(ClientAdmission::new(
                    std::net::Ipv4Addr::new(entry[0], entry[1], entry[2], entry[3]),
                    entry[4..].try_into().unwrap(),
                )?);
            }
        }
        let login_address = if with_login {
            let mut bytes = [0; 6];
            channel.read_exact(&mut bytes).map_err(input_error)?;
            let target = address(&bytes);
            if target.ip() != registration_address.ip() {
                return Err("peer_address_invalid");
            }
            Some(target)
        } else {
            None
        };
        let idle = channel.idle_observer();
        let failed = AtomicBool::new(false);
        let stopped = || failed.load(Ordering::Acquire) || !idle();
        let network = Control::new(channel.started, &stopped).with_deadline(channel.deadline);
        let admission = owner.connection_admission()?;
        let listener =
            Listener::bind(registration_address, &network)?.with_admission(admission.clone());
        let address = listener.local_addr()?;
        let login_endpoint = login_address
            .map(|address| {
                let transport = registration_tls
                    .as_ref()
                    .ok_or("account_admission_required")?;
                Ok::<_, &'static str>((
                    Listener::bind(address, &network)?.with_admission(admission),
                    transport.clone(),
                ))
            })
            .transpose()?;
        let deadline = channel.started + lifetime;
        let mut ready = serde_json::json!({"state":"ready", "address":address.to_string(), "instance":owner.authority_instance()?});
        if let Some((listener, _)) = &login_endpoint {
            let login = listener.local_addr()?;
            let mut selection = if publish_services {
                let mut length = [0; 4];
                channel.read_exact(&mut length).map_err(input_error)?;
                let size = u32::from_be_bytes(length) as usize;
                if size > services::MAX_BYTES {
                    return Err("account_services_invalid");
                }
                let mut bytes = vec![0; size];
                channel.read_exact(&mut bytes).map_err(input_error)?;
                services::Services::parse(&bytes, login.port())?
            } else {
                services::Services::default()
            };
            if selection.registration.is_some()
                || selection
                    .administrator
                    .as_ref()
                    .is_some_and(|service| service.port == address.port())
            {
                return Err("account_services_invalid");
            }
            selection.registration = Some(services::Service {
                authority: owner.authority_instance()?,
                port: address.port(),
                mail_configured: false,
                approval_required: None,
            });
            owner.publish_services(selection, Some(Arc::clone(&approvals)), &initial)?;
            ready["loginAddress"] = login.to_string().into();
        }
        let mut challenges =
            EmailChallenges::new(deployment).map_err(|_| "account_input_invalid")?;
        let mut service = if let Some(tls) = registration_tls {
            Service::supervised_registration(
                listener,
                tls,
                deadline,
                &stopped,
                if budget.is_empty() {
                    Service::MAX_ACCEPTED
                } else {
                    Service::MAX_DEPLOYMENT_ACCEPTED
                },
            )?
        } else {
            let pairing = pairing.ok_or("account_admission_required")?;
            if budget.is_empty() {
                Service::supervised(listener, pairing, deadline, &stopped)?
            } else {
                Service::deployment(
                    listener,
                    pairing,
                    deadline,
                    &stopped,
                    Service::MAX_DEPLOYMENT_ACCEPTED,
                )?
            }
            .admit_clients(clients)?
        };
        let control = MailControl::new(deadline, &cancelled).with_cancelled(&stopped);
        std::thread::scope(|scope| {
            if let Err(error) = send(&mut channel, &ready) {
                return close_listener(&mut service, Err(error));
            }
            channel.deadline = deadline;
            let directory = &directory;
            let login_thread = login_endpoint
                .map(|(listener, transport)| {
                    let supervisor = input.as_fd();
                    let (control, stopped, failed) = (&control, &stopped, &failed);
                    std::thread::Builder::new()
                        .name("account-login".into())
                        .spawn_scoped(scope, move || {
                            let reserved = AtomicUsize::new(0);
                            let run = || {
                                let result = login(
                                    directory, &listener, &transport, control, stopped, supervisor,
                                    &reserved,
                                );
                                if result.is_err() {
                                    failed.store(true, Ordering::Release);
                                    if let Err(error) =
                                        shutdown(supervisor.as_raw_fd(), Shutdown::Read)
                                        && error != nix::errno::Errno::ENOTCONN
                                    {
                                        return Err("account_cleanup_failed");
                                    }
                                }
                                result
                            };
                            std::thread::scope(|lanes| {
                                let peer = std::thread::Builder::new()
                                    .name("account-peer".into())
                                    .spawn_scoped(lanes, run)
                                    .map_err(|_| "account_listener_spawn_failed")?;
                                let local = run();
                                let remote = peer.join().map_err(|_| "account_listener_failed")?;
                                local.and(remote)
                            })
                        })
                        .map_err(|_| "account_listener_spawn_failed")
                })
                .transpose();
            let login_thread = match login_thread {
                Ok(thread) => thread,
                Err(error) => return close_listener(&mut service, Err(error)),
            };
            let result = (|| {
                for workflow in 0..workflows {
                    if stopped() || Instant::now() >= deadline {
                        break;
                    }
                    let observe = |candidate: &ekdys_peer::account::Candidate, phase| {
                        send(
                            &mut channel,
                            &serde_json::json!({
                                "state": match phase { PasswordChangePhase::Prepared => "prepared", PasswordChangePhase::Committed => "committed" },
                                "recordHash":encode_hex(&candidate.hash), "revision":candidate.revision,
                            }),
                        )
                    };
                    let result = if with_login {
                        UserDirectory::serve_shared_registration(
                            directory,
                            &mut service,
                            &mut challenges,
                            &mailer,
                            &approvals,
                            &control,
                            observe,
                        )
                    } else {
                        directory
                            .lock()
                            .map_err(|_| "user_directory_retired")?
                            .serve_email(
                                &mut service,
                                &mut challenges,
                                &mailer,
                                &approvals,
                                &control,
                                observe,
                            )
                    };
                    match result {
                        Ok(()) => (),
                        Err(code) if listener_stopped(code, deadline, &stopped) => break,
                        Err("peer_admission_exhausted") if with_login => break,
                        Err(code) if !budget.is_empty() && email_workflow_rejected(code) => {
                            let selection = directory
                                .lock()
                                .map_err(|_| "user_directory_retired")?
                                .current_selection(&control);
                            match selection {
                                Err(code) if listener_stopped(code, deadline, &stopped) => break,
                                result => {
                                    result?;
                                }
                            }
                            send(
                                &mut channel,
                                &serde_json::json!({"state":"rejected", "workflow":workflow, "code":code}),
                            )?;
                        }
                        Err(code) => return Err(code),
                    }
                }
                Ok(())
            })();
            let registration = close_listener(&mut service, result);
            if registration.is_err() {
                failed.store(true, Ordering::Release);
            }
            // Login may be asleep in poll on the network and supervisor FDs.
            // Shut down local input on fatal failure to wake it without an idle timer.
            let wake = if registration.is_err() && login_thread.is_some() {
                match shutdown(input.as_fd().as_raw_fd(), Shutdown::Read) {
                    Ok(()) | Err(nix::errno::Errno::ENOTCONN) => Ok(()),
                    Err(_) => Err("account_cleanup_failed"),
                }
            } else {
                Ok(())
            };
            let login = login_thread.map_or(Ok(()), |thread| {
                thread.join().map_err(|_| "account_listener_failed")?
            });
            if wake.is_err() || login.is_err_and(|error| error.contains("cleanup_failed")) {
                return Err(
                    if registration.is_err_and(|error| error.contains("unknown"))
                        || login.is_err_and(|error| error.contains("unknown"))
                    {
                        "account_unknown_cleanup_failed"
                    } else {
                        "account_cleanup_failed"
                    },
                );
            }
            registration.and(login)
        })
    })();
    close(
        directory
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        result,
    )
}
