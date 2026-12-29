//! Optional password-only listener for the selected application's account calls.
use super::remote_email::{MailboxConfig, RegistrationEndpoint};
use super::*;
use ekdys_core::encoding::parse_hex;
use ekdys_peer::{Control, Listener, PasswordServer, account::services};
use ekdys_server::{
    Command,
    accounts::{
        users::{PluginApplication, PluginSessionPolicy},
        verification::EmailChallenges,
    },
    queue::Sender,
};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::{Arc, Mutex, atomic::Ordering},
};

pub(in crate::app) struct Endpoint {
    pub(in crate::app) connections: ekdys_server::accounts::users::Connections,
    pub(in crate::app) admission: ekdys_peer::admission::Admission,
    directory: Arc<Mutex<UserDirectory>>,
    listener: Listener,
    password_server: PasswordServer,
    pub(in crate::app) runtime: ekdys_server::net::RuntimeLimits,
    login_limits: ekdys_server::connections::Limits,
    package: [u8; 32],
    action: Arc<str>,
    policy: PluginSessionPolicy,
    registration: Option<RegistrationEndpoint>,
}

type AccountAndApplication<'a> = (&'a [OsString], &'a [OsString]);

struct Options<'a> {
    limits: Option<ekdys_server::connections::Limits>,
    announcements: Option<&'a Path>,
    additional_source: Option<Ipv4Addr>,
    registration: Option<MailboxConfig<'a>>,
    publish_services: bool,
}

fn options(args: &[OsString]) -> Result<Options<'_>, &'static str> {
    let (limits, mut args) = listeners::limits(args)?;
    let mut announcements = None;
    if let [flag, file, rest @ ..] = args
        && flag == "--announcements"
    {
        let file = Path::new(file);
        if !file.is_absolute() {
            return Err("account_input_invalid");
        }
        announcements = Some(file);
        args = rest;
    }
    let additional_source = if let [flag, address, rest @ ..] = args
        && flag == "--additional-source"
    {
        let source: Ipv4Addr = text(address)?.parse().map_err(|_| "peer_source_invalid")?;
        if !source.is_private() {
            return Err("peer_source_invalid");
        }
        args = rest;
        Some(source)
    } else {
        None
    };
    let publish_services = matches!(args.first(), Some(flag) if flag == "--publish-services");
    if publish_services {
        args = &args[1..];
    }
    let registration = match args {
        [] => None,
        [flag, mail, hash, roots, approvals] if flag == "--registration" => {
            Some(MailboxConfig::parse(mail, hash, roots, approvals)?)
        }
        _ => return Err("account_input_invalid"),
    };
    Ok(Options {
        limits,
        announcements,
        additional_source,
        registration,
        publish_services,
    })
}

pub(in crate::app) fn registration_enabled(account: &[OsString]) -> Result<bool, &'static str> {
    Ok(options(account.get(5..).ok_or("account_input_invalid")?)?
        .registration
        .is_some())
}

pub(in crate::app) fn publishes_services(account: &[OsString]) -> Result<bool, &'static str> {
    Ok(options(account.get(5..).ok_or("account_input_invalid")?)?.publish_services)
}

pub(in crate::app) fn split(
    args: &[OsString],
) -> Result<Option<AccountAndApplication<'_>>, &'static str> {
    if args.first().is_none_or(|flag| flag != "--plugin-account") {
        return Ok(None);
    }
    let end = args
        .iter()
        .enumerate()
        .skip(6)
        .find_map(|(index, arg)| (arg == ekdys_server::current::input::FLAG).then_some(index))
        .ok_or("current_binding_required")?;
    let account = &args[1..end];
    registration_enabled(account)?;
    let app = &args[end..];
    let selected =
        ekdys_server::current::input::arguments(app)?.ok_or("current_binding_required")?;
    if selected[0] != "--serve" || account[1] != app[1] {
        return Err("account_plugin_deployment_invalid");
    }
    Ok(Some((account, app)))
}

pub(in crate::app) fn binding(args: &[OsString]) -> Result<([u8; 32], &str), &'static str> {
    let [_, _, _, package, action, ..] = args else {
        return Err("account_input_invalid");
    };
    let package = parse_hex::<32>(text(package)?)
        .filter(|value| *value != [0; 32])
        .ok_or("account_plugin_policy_invalid")?;
    let action = text(action)?;
    if action.len() > 32
        || !action
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_lowercase)
        || !action
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err("account_plugin_action_invalid");
    }
    Ok((package, action))
}

pub(in crate::app) fn prepare(args: &[OsString]) -> Result<Endpoint, &'static str> {
    let [path, deployment, hash, _, _, optional @ ..] = args else {
        return Err("account_input_invalid");
    };
    let (package, action) = binding(args)?;
    let deployment = text(deployment)?;
    let options = options(optional)?;
    let input = io::stdin();
    let output = io::stdout();
    let mut channel = Channel::with_output(input.as_fd(), output.as_fd())?;
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(channel.deadline, &cancelled);
    let mut root = Zeroizing::new([0; 32]);
    channel.read_exact(&mut *root).map_err(input_error)?;
    let mut directory = UserDirectory::open(
        Path::new(path),
        deployment,
        text(hash)?,
        UserDirectoryKey::new(root)?,
        &control,
    )?;
    let configured = (|| {
        current::bind(&mut directory, &mut channel, &control)?;
        if let Some(path) = options.announcements {
            let mut key = Zeroizing::new([0; 32]);
            channel.read_exact(&mut *key).map_err(input_error)?;
            directory.open_announcements(path, key)?;
        }
        let policy = PluginSessionPolicy::read(&mut channel)?;
        if !policy.admits(&package, false) {
            return Err("account_plugin_policy_invalid");
        }
        let mut address = [0; 6];
        channel.read_exact(&mut address).map_err(input_error)?;
        let bind = Ipv4Addr::new(address[0], address[1], address[2], address[3]);
        if !bind.is_loopback() && !bind.is_private() {
            return Err("peer_address_invalid");
        }
        let mut password_server = PasswordServer::read_local(&mut channel)?;
        if let Some(source) = options.additional_source {
            if !bind.is_private() {
                return Err("peer_source_invalid");
            }
            password_server = password_server.with_additional_source(source)?;
        }
        let network = Control::new(channel.started, &|| false).with_deadline(channel.deadline);
        let runtime = ekdys_server::net::RuntimeLimits::resolve(directory.runtime_policy()?)?;
        let admission = directory.connection_admission()?;
        let listener = Listener::bind(
            SocketAddrV4::new(bind, u16::from_be_bytes([address[4], address[5]])),
            &network,
        )?
        .with_admission(admission.clone());
        let registration = options
            .registration
            .map(|config| {
                let (approvals, mailer) = config.open(deployment, &mut channel, &control)?;
                let mut port = [0; 2];
                channel.read_exact(&mut port).map_err(input_error)?;
                Ok::<_, &'static str>(RegistrationEndpoint {
                    listener: Listener::bind(
                        SocketAddrV4::new(bind, u16::from_be_bytes(port)),
                        &network,
                    )?
                    .with_admission(admission.clone()),
                    approvals,
                    mailer,
                    challenges: EmailChallenges::new(deployment)
                        .map_err(|_| "account_input_invalid")?,
                })
            })
            .transpose()?;
        let login = listener.local_addr()?;
        let mut published = if options.publish_services {
            let mut length = [0; 4];
            channel.read_exact(&mut length).map_err(input_error)?;
            let len = u32::from_be_bytes(length) as usize;
            if len > services::MAX_BYTES {
                return Err("account_services_invalid");
            }
            let mut body = vec![0; len];
            channel.read_exact(&mut body).map_err(input_error)?;
            let published = services::Services::parse(&body, login.port())?;
            if published.registration.is_some() {
                return Err("account_services_invalid");
            }
            published
        } else {
            services::Services::default()
        };
        if let Some(registration) = &registration {
            let port = registration.listener.local_addr()?.port();
            if published
                .administrator
                .as_ref()
                .is_some_and(|route| route.port == port)
            {
                return Err("account_services_invalid");
            }
            published.registration = Some(services::Service {
                port,
                authority: directory.authority_instance()?,
                mail_configured: false,
                approval_required: None,
            });
        }
        if registration.is_some() || options.publish_services {
            directory.publish_services(
                published,
                registration
                    .as_ref()
                    .map(|endpoint| Arc::clone(&endpoint.approvals)),
                &control,
            )?;
        }
        Ok((
            admission,
            listener,
            password_server,
            policy,
            registration,
            runtime,
        ))
    })();
    match configured {
        Ok((admission, listener, password_server, policy, registration, runtime)) => Ok(Endpoint {
            connections: directory.connections()?,
            admission,
            directory: Arc::new(Mutex::new(directory)),
            listener,
            password_server,
            login_limits: options.limits.unwrap_or(runtime.connections),
            runtime,
            policy,
            package,
            action: action.into(),
            registration,
        }),
        Err(error) => close(directory, Err(error)).and(Err(error)),
    }
}

impl Endpoint {
    pub(in crate::app) fn close(self) -> Result<(), &'static str> {
        self.retire(Ok(()))
    }

    fn retire(&self, result: Result<(), &'static str>) -> Result<(), &'static str> {
        let mut directory = self
            .directory
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        finish_cleanup(result, directory.retire())
    }

    #[cfg(feature = "sqlcipher")]
    pub(in crate::app) fn application_accounts(
        &self,
    ) -> Option<ekdys_server::accounts::users::ApplicationAccounts> {
        Some(ekdys_server::accounts::users::ApplicationAccounts::new(
            self.directory.clone(),
            self.registration.is_some(),
        ))
    }

    pub(in crate::app) fn action(&self) -> Arc<str> {
        self.action.clone()
    }

    pub(in crate::app) fn ready(&self) -> Result<serde_json::Value, &'static str> {
        let directory = self
            .directory
            .lock()
            .map_err(|_| "user_directory_retired")?;
        let mut ready = serde_json::json!({
            "state":"account-plugins-ready",
            "address":self.listener.local_addr()?,
            "instance":directory.authority_instance()?,
            "background":self.policy.admits(&self.package, true),
        });
        if let Some(registration) = &self.registration {
            ready["registrationAddress"] = registration.listener.local_addr()?.to_string().into();
        }
        Ok(ready)
    }

    pub(in crate::app) fn run(
        mut self,
        bus: Sender<Command>,
        application: Arc<str>,
        shutdown: &AtomicBool,
        deadline: Instant,
    ) -> Result<Option<serde_json::Value>, &'static str> {
        let registered_accounts = self.registration.is_some();
        let served = self.serve(&bus, &application, shutdown, deadline);
        let receipt = served.and_then(|()| {
            if !registered_accounts {
                return Ok(None);
            }
            let cancelled = AtomicBool::new(false);
            let control = MailControl::new(deadline, &cancelled);
            let mut directory = self
                .directory
                .lock()
                .map_err(|_| "account_directory_selection_unknown")?;
            directory.current_selection(&control).map_err(|code| {
                if code.contains("cleanup_failed") {
                    "account_unknown_cleanup_failed"
                } else {
                    "account_directory_selection_unknown"
                }
            })?;
            let selection = directory.selection()?;
            Ok(Some(serde_json::json!({
                "state":"account-directory",
                "instance":directory.authority_instance()?,
                "recordHash":selection.record_hash(),
                "revision":selection.revision(),
            })))
        });
        let status = receipt.as_ref().map(|_| ()).map_err(|code| *code);
        self.retire(status)?;
        receipt
    }

    fn serve(
        &mut self,
        bus: &Sender<Command>,
        application: &Arc<str>,
        shutdown: &AtomicBool,
        deadline: Instant,
    ) -> Result<(), &'static str> {
        let directory = self.directory.as_ref();
        let listeners = listeners::Listeners::default();
        let registration = self.registration.take();
        let registered_accounts = registration.is_some();
        let stopped = || shutdown.load(Ordering::Acquire) || listeners.stopped();
        let control = MailControl::new(deadline, shutdown).with_cancelled(&stopped);
        let login = listeners::Login {
            listener: &self.listener,
            transport: &self.password_server,
            limits: self.login_limits,
            deadline,
            stopped: &stopped,
            supervisor: None,
        };
        std::thread::scope(|scope| {
            let registration = registration
                .map(|endpoint| {
                    let stopped = &stopped;
                    let control = &control;
                    let listeners = &listeners;
                    let transport = self.password_server.clone();
                    std::thread::Builder::new()
                        .name("account-registration".into())
                        .spawn_scoped(scope, move || {
                            listeners.run(|| endpoint.serve(directory, transport, control, stopped))
                        })
                        .map_err(|_| "account_listener_spawn_failed")
                })
                .transpose()?;
            let accounts = listeners.serve_logins(login, |connection, network| {
                let outcome = UserDirectory::serve_shared_application_session(
                    directory,
                    connection,
                    network,
                    &control,
                    &self.policy,
                    PluginApplication::for_actor(bus, self.package, application, &self.action)
                        .with_registered_accounts(registered_accounts),
                );
                match outcome {
                    Ok(()) => Ok(()),
                    // A lost peer reply only ends this connection. A local
                    // change with unknown outcome needs supervisor reconciliation.
                    Err(code)
                        if code.contains("cleanup_failed")
                            || (code.contains("unknown")
                                && code != "peer_conversation_unknown") =>
                    {
                        Err(code)
                    }
                    Err(_) if stopped() => Ok(()),
                    Err(code) if Instant::now() >= deadline => Err(code),
                    Err(_)
                        if directory
                            .lock()
                            .is_ok_and(|owner| owner.authority_instance().is_ok()) =>
                    {
                        Ok(())
                    }
                    Err(code) => Err(code),
                }
            });
            let registration = registration.map_or(Ok(()), |thread| {
                thread.join().unwrap_or(Err("account_listener_failed"))
            });
            listeners::combine(registration, accounts)
        })
    }
}
