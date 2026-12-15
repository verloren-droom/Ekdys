//! Trusted assembly selects one ordinary device. The directory owns its session.
use super::*;
use ekdys_peer::{
    Control, Conversation, Listener, Pairing, PasswordServer,
    account::{DeviceSelection, services, session as protocol},
};
mod devices;
mod email;
mod plugins;
pub use email::email_workflow_rejected;
pub use plugins::{AccountData, PluginApplication, PluginSessionPolicy};
#[cfg(feature = "media")]
mod media;
#[cfg(feature = "media")]
pub use media::{MediaAccess, PluginMediaAccess, PluginMediaEndpoint, SharedMediaAccess};
mod rotation;
pub use devices::DeviceChangePhase;
pub use rotation::PasswordChangePhase;

/// A refused connection or a session ending independently of the listener.
pub fn password_workflow_rejected(code: &str) -> bool {
    matches!(
        code,
        "account_unauthorized"
            | "account_session_revoked"
            | "account_session_expired"
            | "peer_transport_failed"
            | "peer_conversation_unknown"
            | "peer_deadline_exceeded"
            | "peer_tls_rejected"
            | "peer_identity_rejected"
            | "peer_payload_too_large"
            | "peer_protocol_rejected"
            | "peer_scope_mismatch"
            | "peer_account_protocol"
            | "peer_account_command_invalid"
            | "account_connection_invalid"
            | "peer_conversation_full"
            | "peer_account_logout_required"
            | "announcement_poll_failed"
            | "announcement_cleanup_failed"
            | "announcement_unknown"
            | "announcement_unknown_cleanup_failed"
            | "user_login_rate_limited"
    )
}

enum PasswordTransport {
    MutualTls {
        pairing: Pairing,
        require_approval: bool,
    },
    ServerTls(PasswordServer),
}

pub(super) struct PublishedServices {
    pub(super) routes: services::Services,
    registration: Option<Arc<crate::accounts::registration::RegistrationApprovals>>,
}

impl UserDirectory {
    pub fn publish_services(
        &mut self,
        routes: services::Services,
        registration: Option<Arc<crate::accounts::registration::RegistrationApprovals>>,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.require_current(control)?;
        self.0.as_mut().ok_or("user_directory_retired")?.services = Some(PublishedServices {
            routes,
            registration,
        });
        Ok(())
    }

    pub fn select_user(
        &mut self,
        id: &str,
        control: &MailControl<'_>,
    ) -> Result<ekdys_peer::account::password::UserSelection, &'static str> {
        self.require_current(control)?;
        let active = self.active()?;
        let selected = ekdys_peer::account::password::UserSelection::new(
            &encode_hex(&active.authority_instance),
            &encode_hex(&active.deployment),
            id,
        )?;
        self.selected_user(&selected)?;
        self.require_current(control)?;
        Ok(selected)
    }
    fn selected_user(
        &self,
        selected: &ekdys_peer::account::password::UserSelection,
    ) -> Result<(), &'static str> {
        selected.to_bytes()?;
        let active = self.active()?;
        if selected.instance != active.authority_instance
            || selected.deployment != active.deployment
            || !active
                .users
                .iter()
                .any(|user| user.enabled && user.id == selected.user)
        {
            return Err("account_unauthorized");
        }
        Ok(())
    }
    /// One independently admitted mTLS client, bound to this exact ordinary user.
    pub fn serve_password_session(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        selected: &ekdys_peer::account::password::UserSelection,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.serve_password_with_plugins(
            listener,
            pairing,
            selected,
            network,
            control,
            &PluginSessionPolicy::default(),
        )
    }

    pub fn serve_password_with_plugins(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        selected: &ekdys_peer::account::password::UserSelection,
        network: &Control<'_>,
        control: &MailControl<'_>,
        plugins: &PluginSessionPolicy,
    ) -> Result<(), &'static str> {
        self.serve_password_connection(
            listener,
            PasswordTransport::MutualTls {
                pairing,
                require_approval: false,
            },
            Some(selected),
            network,
            control,
            (plugins, None),
        )
        .map(drop)
    }

    pub fn serve_approved_password_connection(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        selected: &ekdys_peer::account::password::UserSelection,
        network: &Control<'_>,
        control: &MailControl<'_>,
        plugins: &PluginSessionPolicy,
    ) -> Result<(), &'static str> {
        if !network.is_live() || self.active()?.current_authority.is_none() {
            return Err("user_client_approval_invalid");
        }
        self.serve_password_connection(
            listener,
            PasswordTransport::MutualTls {
                pairing,
                require_approval: true,
            },
            Some(selected),
            network,
            control,
            (plugins, None),
        )
        .map(drop)
    }

    pub fn serve_password_without_client_certificate(
        &mut self,
        listener: &Listener,
        transport: PasswordServer,
        selected: &ekdys_peer::account::password::UserSelection,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<bool, &'static str> {
        if self.active()?.current_authority.is_none() {
            return Err("user_client_approval_invalid");
        }
        self.serve_password_connection(
            listener,
            PasswordTransport::ServerTls(transport),
            Some(selected),
            network,
            control,
            (&PluginSessionPolicy::default(), None),
        )
    }

    pub fn serve_directory_password_session(
        &mut self,
        listener: &Listener,
        transport: PasswordServer,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        DirectoryAccess::Exclusive(self)
            .serve_directory_password_session(listener, transport, network, control)
    }

    pub fn serve_shared_password_session(
        directory: &std::sync::Mutex<Self>,
        listener: &Listener,
        transport: PasswordServer,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        DirectoryAccess::Shared(directory)
            .serve_directory_password_session(listener, transport, network, control)
    }

    /// Serve the same public password session with a trusted application binding.
    pub fn serve_directory_application_session(
        &mut self,
        listener: &Listener,
        transport: PasswordServer,
        network: &Control<'_>,
        control: &MailControl<'_>,
        policy: &PluginSessionPolicy,
        application: PluginApplication<'_>,
    ) -> Result<(), &'static str> {
        if !application.admitted_by(policy) {
            return Err("account_plugin_policy_invalid");
        }
        self.serve_password_connection(
            listener,
            PasswordTransport::ServerTls(transport),
            None,
            network,
            control,
            (policy, Some(application)),
        )
        .map(drop)
    }

    fn serve_password_connection(
        &mut self,
        listener: &Listener,
        transport: PasswordTransport,
        selected: Option<&ekdys_peer::account::password::UserSelection>,
        network: &Control<'_>,
        control: &MailControl<'_>,
        (plugins, application): (&PluginSessionPolicy, Option<PluginApplication<'_>>),
    ) -> Result<bool, &'static str> {
        DirectoryAccess::Exclusive(self).serve_password_connection(
            listener,
            transport,
            selected,
            network,
            control,
            (plugins, application),
        )
    }

    /// Concurrent connections share one activated directory. Idle connections
    /// retain only their session, TLS stream and package-scoped leases.
    pub fn serve_shared_application_session(
        directory: &std::sync::Mutex<Self>,
        listener: &Listener,
        transport: PasswordServer,
        network: &Control<'_>,
        control: &MailControl<'_>,
        policy: &PluginSessionPolicy,
        application: PluginApplication<'_>,
    ) -> Result<(), &'static str> {
        if !application.admitted_by(policy) {
            return Err("account_plugin_policy_invalid");
        }
        DirectoryAccess::Shared(directory)
            .serve_password_connection(
                listener,
                PasswordTransport::ServerTls(transport),
                None,
                network,
                control,
                (policy, Some(application)),
            )
            .map(drop)
    }

    fn authenticate_password_material(
        &mut self,
        conversation: &mut Conversation<'_, '_>,
        selected: &ekdys_peer::account::password::UserSelection,
        started: Instant,
        control: &MailControl<'_>,
    ) -> Result<(UserSession, Zeroizing<Vec<u8>>), &'static str> {
        use ekdys_peer::account::password;
        let received = password::UserSelection::parse(&conversation.receive()?)?;
        if &received != selected {
            return Err("account_unauthorized");
        }
        self.authenticate_password_selected(conversation, selected, started, control)
    }

    fn authenticate_password(
        &mut self,
        conversation: &mut Conversation<'_, '_>,
        selected: &ekdys_peer::account::password::UserSelection,
        started: Instant,
        control: &MailControl<'_>,
    ) -> Result<UserSession, &'static str> {
        self.authenticate_password_material(conversation, selected, started, control)
            .map(|(session, _)| session)
    }

    fn authenticate_password_selected(
        &mut self,
        conversation: &mut Conversation<'_, '_>,
        selected: &ekdys_peer::account::password::UserSelection,
        started: Instant,
        control: &MailControl<'_>,
    ) -> Result<(UserSession, Zeroizing<Vec<u8>>), &'static str> {
        self.password_challenge(conversation, selected, control)?;
        let secret = conversation.receive()?;
        if secret.len() != 64 {
            return Err("account_unauthorized");
        }
        let password = std::str::from_utf8(&secret).map_err(|_| "account_unauthorized")?;
        let session = self.login(
            &format!("user:{}", encode_hex(&selected.user)),
            password,
            started,
            control,
        )?;
        Ok((session, secret))
    }

    fn password_challenge(
        &mut self,
        conversation: &mut Conversation<'_, '_>,
        selected: &ekdys_peer::account::password::UserSelection,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        use ekdys_peer::account::password;
        self.require_current(control)?;
        let active = self.active()?;
        if selected.instance != active.authority_instance
            || selected.deployment != active.deployment
        {
            return Err("account_unauthorized");
        }
        conversation.send(&password::challenge(
            selected,
            &conversation.account_binding()?,
        )?)
    }
    pub fn select_device(
        &mut self,
        id: &str,
        generation: u64,
        key: &str,
        control: &MailControl<'_>,
    ) -> Result<DeviceSelection, &'static str> {
        self.require_current(control)?;
        let active = self.active()?;
        let selection = DeviceSelection::new(
            &encode_hex(&active.authority_instance),
            &encode_hex(&active.deployment),
            id,
            &generation.to_string(),
            key,
        )?;
        self.selected_device(&selection)?;
        self.require_current(control)?;
        Ok(selection)
    }
    fn selected_device(&self, selection: &DeviceSelection) -> Result<(), &'static str> {
        selection.validate()?;
        let active = self.active()?;
        if selection.instance != active.authority_instance
            || selection.deployment != active.deployment
            || !active.users.iter().any(|user| {
                user.enabled
                    && user.id == selection.user
                    && user
                        .devices
                        .contains(&Device::signing_key(selection.generation, selection.key))
            })
        {
            return Err("account_unauthorized");
        }
        Ok(())
    }
    /// One mTLS admitted connection, no administrator or credential management.
    pub fn serve_device_session(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        selected: &DeviceSelection,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.require_current(control)?;
        self.selected_device(selected)?;
        if !pairing.has_scope(protocol::SCOPE) {
            return Err("peer_scope_mismatch");
        }
        let started = Instant::now();
        listener.converse(pairing, &network.with_limit(4096), |conversation| {
            let received = DeviceSelection::parse(&conversation.receive()?)?;
            if &received != selected {
                return Err("account_unauthorized");
            }
            self.require_current(control)?;
            self.selected_device(selected)?;
            let binding = conversation.account_binding()?;
            let challenge = self.prepare_device_login(
                &format!("user:{}", encode_hex(&selected.user)),
                selected.generation,
                &encode_hex(&selected.key),
                started,
                control,
            )?;
            conversation.send(&challenge.remote_message(selected, &binding)?)?;
            let signature = conversation.receive()?;
            let signature = signature
                .as_slice()
                .try_into()
                .map_err(|_| "account_unauthorized")?;
            let session = challenge.authenticate_remote(self, selected, &binding, signature)?;
            DirectoryAccess::Exclusive(self).remote_session(
                session,
                selected.user,
                &protocol::identity(selected)?,
                conversation,
                control,
                (&PluginSessionPolicy::default(), None, None),
            )
        })?;
        self.require_current(control)
    }
    fn remote_identity(
        &mut self,
        session: &mut UserSession,
        user: [u8; 16],
        expected: &[u8],
        conversation: &mut Conversation<'_, '_>,
        control: &MailControl<'_>,
        prefix: &[u8],
    ) -> Result<(), &'static str> {
        self.with_session(session, control, |identity, current| {
            if identity.id() != format!("user:{}", encode_hex(&user)) || identity.role() != "user" {
                return Err("account_unauthorized");
            }
            let mut response = prefix.to_vec();
            response.extend_from_slice(expected);
            current()?;
            conversation.send(&response)
        })
    }
}

enum DirectoryAccess<'a> {
    Exclusive(&'a mut UserDirectory),
    Shared(&'a std::sync::Mutex<UserDirectory>),
}
impl DirectoryAccess<'_> {
    fn serve_directory_password_session(
        &mut self,
        listener: &Listener,
        transport: PasswordServer,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.with(control, |owner| {
            if !network.is_live() || owner.active()?.current_authority.is_none() {
                return Err("user_client_approval_invalid");
            }
            Ok(())
        })?;
        self.serve_password_connection(
            listener,
            PasswordTransport::ServerTls(transport),
            None,
            network,
            control,
            (&PluginSessionPolicy::default(), None),
        )
        .map(drop)
    }

    fn with<T>(
        &mut self,
        control: &MailControl<'_>,
        operation: impl FnOnce(&mut UserDirectory) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        match self {
            Self::Exclusive(owner) => operation(owner),
            Self::Shared(directory) => {
                let mut owner = directory.lock().map_err(|_| "user_directory_retired")?;
                check(control)?;
                operation(&mut owner)
            }
        }
    }
    fn serve_password_connection(
        &mut self,
        listener: &Listener,
        transport: PasswordTransport,
        selected: Option<&ekdys_peer::account::password::UserSelection>,
        network: &Control<'_>,
        control: &MailControl<'_>,
        (plugins, application): (&PluginSessionPolicy, Option<PluginApplication<'_>>),
    ) -> Result<bool, &'static str> {
        use ekdys_peer::account::{live, password, services};
        let authentication = control.until(network.deadline());
        let approval = self.with(&authentication, |owner| {
            owner.require_current(&authentication)?;
            if let Some(selected) = selected {
                owner.selected_user(selected)?;
            }
            if plugins.enabled()
                && (!network.is_live() || owner.active()?.current_authority.is_none())
            {
                return Err("account_plugin_policy_invalid");
            }
            let scope = if network.is_live() {
                live::SCOPE
            } else {
                password::SCOPE
            };
            Ok(match &transport {
                PasswordTransport::MutualTls {
                    pairing,
                    require_approval,
                } => {
                    if !pairing.has_scope(scope) {
                        return Err("peer_scope_mismatch");
                    }
                    require_approval
                        .then(|| {
                            owner.approved_client(
                                &selected.ok_or("account_unauthorized")?.user,
                                pairing.peer_sha256(),
                                &authentication,
                            )
                        })
                        .transpose()?
                }
                PasswordTransport::ServerTls(_) => None,
            })
        })?;
        let public = matches!(&transport, PasswordTransport::ServerTls(_));
        let resumable = public && network.is_live();
        let operation = |conversation: &mut Conversation<'_, '_>| {
            let authentication = control.until(conversation.deadline());
            let frame = conversation.receive()?;
            if public {
                if resumable
                    && selected.is_none()
                    && let Some((selection, include_policy)) = services::selection(&frame)?
                {
                    let directory = self.with(&authentication, |owner| {
                        let active = owner.active()?;
                        if selection[..32] != active.authority_instance
                            || selection[32..] != active.deployment
                        {
                            return Err("account_unauthorized");
                        }
                        let published = owner.active()?.services.as_ref();
                        let mut services = published
                            .map(|selection| selection.routes.clone())
                            .unwrap_or_default();
                        if let Some(route) = &mut services.registration {
                            route.approval_required = None;
                            if let Some(approvals) =
                                published.and_then(|selection| selection.registration.as_ref())
                            {
                                route.mail_configured = false;
                                if let Ok((required, configured)) = approvals.public_policy() {
                                    route.mail_configured = configured;
                                    route.approval_required = include_policy.then_some(required);
                                }
                            }
                        }
                        if !conversation.is_same_host() {
                            services.administrator = None;
                        }
                        owner.require_current(&authentication)?;
                        serde_json::to_vec(&services).map_err(|_| "account_services_invalid")
                    })?;
                    conversation.send(&directory)?;
                    return Ok(true);
                }
                let probe = self.with(&authentication, |owner| {
                    owner.require_current(&authentication)?;
                    let active = owner.active()?;
                    password::accept_probe(&frame, &active.authority_instance, &active.deployment)
                })?;
                if probe {
                    conversation.send(&frame)?;
                    return Ok(true);
                }
            }
            let mailbox = if resumable && selected.is_none() {
                password::MailboxLogin::parse(&frame)?
            } else {
                None
            };
            let mut received = match &mailbox {
                Some(login) => login.selection.clone(),
                None => password::UserSelection::parse(&frame)?,
            };
            if selected.is_some_and(|selected| selected != &received) {
                return Err("account_unauthorized");
            }
            let (mut session, revoke) = if resumable {
                self.with(&authentication, |owner| {
                    owner.password_challenge(conversation, &received, &authentication)
                })?;
                let raw = conversation.receive()?;
                use password::Credential;
                let credential = Credential::parse(&raw, true)?;
                drop(raw);
                if let Some(secret) = credential.password() {
                    let id = format!("user:{}", encode_hex(&received.user));
                    let name = mailbox.as_ref().map_or(id.as_str(), |login| login.mailbox);
                    let attempt = self.with(&authentication, |owner| {
                        owner.prepare_password_login(name, Instant::now(), &authentication)
                    })?;
                    let verified = attempt.verify(secret);
                    self.with(&authentication, |owner| {
                        let session = owner.finish_password_login(verified, &authentication)?;
                        received.user = session.password_user(owner.active()?)?;
                        let remember = if let Credential::Remember(_, key) = credential {
                            owner.remember_login(&session, &key)?;
                            Some(key)
                        } else {
                            None
                        };
                        Ok((session, remember))
                    })?
                } else if let Credential::Resume(key) = credential
                    && mailbox.is_none()
                {
                    self.with(&authentication, |owner| {
                        Ok((owner.resume_login(received.user, &key)?, Some(key)))
                    })?
                } else {
                    return Err("account_unauthorized");
                }
            } else {
                (
                    self.with(&authentication, |owner| {
                        owner.authenticate_password_selected(
                            conversation,
                            &received,
                            Instant::now(),
                            &authentication,
                        )
                    })?
                    .0,
                    None,
                )
            };
            if let Some(device) = approval {
                session.bind_approved_client(device);
            }
            self.remote_session(
                session,
                received.user,
                &password::identity(&received)?,
                conversation,
                control,
                (plugins, application, revoke),
            )?;
            Ok(false)
        };
        let probed = match transport {
            PasswordTransport::MutualTls { pairing, .. } => listener.converse(
                pairing,
                &network.with_limit(ekdys_peer::account::plugins::MAX_ATTACHMENT_FRAME_BYTES),
                operation,
            )?,
            PasswordTransport::ServerTls(server) => server.converse(
                listener,
                &network.with_limit(ekdys_peer::account::plugins::MAX_ATTACHMENT_FRAME_BYTES),
                operation,
            )?,
        };
        self.with(control, |owner| owner.require_current(control))?;
        Ok(probed)
    }
    fn remote_session(
        &mut self,
        mut session: UserSession,
        user: [u8; 16],
        identity: &[u8],
        conversation: &mut Conversation<'_, '_>,
        control: &MailControl<'_>,
        (policy, mut application, revoke): (
            &PluginSessionPolicy,
            Option<PluginApplication<'_>>,
            Option<Zeroizing<[u8; 32]>>,
        ),
    ) -> Result<(), &'static str> {
        let result = (|| {
            use crate::accounts::announcements;
            use ekdys_peer::account::{
                announcement, avatar, plugins as commands, presence, profile as presentation,
            };
            enum DeviceDirectoryRequest {
                Presence(Option<presence::Platform>),
                Connection(presence::ConnectionRequest),
            }
            let mut plugins = plugins::PluginSessions::new(policy);
            let mut presence_owner = None;
            let mut offered = None;
            let connected = announcements::now();
            let session_expires = session.expires();
            conversation.cap_live(session_expires);
            let operation = control.until(conversation.deadline());
            let _connection = self.with(&operation, |owner| {
                let ip = conversation.peer_ipv4()?;
                owner.remote_identity(
                    &mut session,
                    user,
                    identity,
                    conversation,
                    &operation,
                    &[],
                )?;
                owner.active()?.connections.open(user, ip, session_expires)
            })?;
            let limit = conversation.command_limit();
            let mut sequence = 1;
            let mut attachments = protocol::AttachmentSequence::default();
            loop {
                let command = if conversation.is_live() {
                    conversation.receive_live()?
                } else {
                    conversation.receive()?
                };
                let operation = control.until(conversation.deadline());
                let attachment =
                    conversation.supports_attachment_calls() && command.first() == Some(&0);
                let opcode = if attachment {
                    attachments.accept(&command)?;
                    commands::CALL
                } else {
                    let opcode =
                        protocol::command(&command, sequence, limit, conversation.is_live())?;
                    sequence += 1;
                    opcode
                };
                if opcode == ekdys_peer::account::rotation::REPLACE {
                    if self.rotate_password(&mut session, &user, conversation, &operation)? {
                        return Ok(());
                    }
                    continue;
                }
                if matches!(opcode, presence::COMMAND | presence::CONNECTION) {
                    let request = if opcode == presence::COMMAND {
                        if !conversation.supports_device_directory() {
                            return Err("peer_account_protocol");
                        }
                        let platform = serde_json::from_slice(&conversation.receive()?)
                            .map_err(|_| "peer_account_command_invalid")?;
                        if presence_owner.is_none() {
                            use ring::rand::{SecureRandom, SystemRandom};
                            let mut key = [0; 16];
                            SystemRandom::new()
                                .fill(&mut key)
                                .map_err(|_| "account_presence_unavailable")?;
                            presence_owner = Some((key, std::sync::Arc::new(())));
                        }
                        DeviceDirectoryRequest::Presence(platform)
                    } else {
                        if !conversation.supports_device_connections() {
                            return Err("peer_account_protocol");
                        }
                        let body = conversation.receive()?;
                        let input =
                            std::str::from_utf8(&body).map_err(|_| "account_connection_invalid")?;
                        let value = ekdys_core::parse_json(input)
                            .map_err(|_| "account_connection_invalid")?;
                        DeviceDirectoryRequest::Connection(
                            serde_json::from_value(value)
                                .map_err(|_| "account_connection_invalid")?,
                        )
                    };
                    self.with(&operation, |owner| {
                        owner.with_active_session(
                            &mut session,
                            &operation,
                            &|_| Ok(()),
                            |active, subject, current| {
                                current()?;
                                let mut reply = command.to_vec();
                                {
                                    let mut directory = active.presence.borrow_mut();
                                    match request {
                                        DeviceDirectoryRequest::Presence(platform) => {
                                            let (key, login) =
                                                presence_owner.as_ref().expect("presence owner");
                                            let now = Instant::now();
                                            let mut listing = directory.update(
                                                subject.id(),
                                                key,
                                                platform,
                                                std::sync::Arc::downgrade(login),
                                                now,
                                                session_expires,
                                            );
                                            if conversation.supports_device_connections() {
                                                listing.connection_status =
                                                    Some(directory.connection_status(
                                                        subject.id(),
                                                        key,
                                                        now,
                                                    )?);
                                            }
                                            serde_json::to_writer(&mut reply, &listing)
                                        }
                                        DeviceDirectoryRequest::Connection(request) => {
                                            let key = presence_owner
                                                .as_ref()
                                                .map(|(key, _)| key.as_slice());
                                            let connection = directory.connection(
                                                subject.id(),
                                                key,
                                                &request,
                                                Instant::now(),
                                            )?;
                                            serde_json::to_writer(&mut reply, &connection)
                                        }
                                    }
                                    .map_err(|_| "account_presence_invalid")?;
                                }
                                current()?;
                                conversation.send(&reply)
                            },
                        )
                    })?;
                    continue;
                }
                match opcode {
                    1 => self.with(&operation, |owner| {
                        owner.remote_identity(
                            &mut session,
                            user,
                            identity,
                            conversation,
                            &operation,
                            &command,
                        )
                    })?,
                    2 => self.with(&operation, |owner| {
                        owner.with_session(&mut session, &operation, |_, current| current())?;
                        if let Some(key) = &revoke {
                            owner.revoke_device_login(user, key);
                        }
                        session.close();
                        drop(presence_owner.take());
                        owner.require_current(&operation)?;
                        conversation.send(&command)?;
                        owner.require_current(&operation)
                    })?,
                    presentation::READ | commands::PROFILE => {
                        let prefix = [command[0], command[1]];
                        let allowed = command[1] == presentation::READ
                            || plugins.permits_profile(&conversation.receive()?);
                        self.with(&operation, |owner| {
                            owner.with_active_session(
                                &mut session,
                                &operation,
                                &|_| Ok(()),
                                |active, subject, current| {
                                    if allowed {
                                        profile::deliver(
                                            active,
                                            subject,
                                            prefix,
                                            conversation,
                                            current,
                                        )
                                    } else {
                                        current()?;
                                        conversation.send(&[prefix[0], prefix[1], 0])
                                    }
                                },
                            )
                        })?;
                    }
                    presentation::WITHDRAW_AVATAR => {
                        let body = conversation.receive()?;
                        let id: [u8; 16] = body
                            .as_slice()
                            .try_into()
                            .map_err(|_| "account_profile_invalid")?;
                        self.with(&operation, |owner| {
                            owner.with_active_session(
                                &mut session,
                                &operation,
                                &|_| Ok(()),
                                |active, subject, current| {
                                    let withdrawn = profile::Profiles::from(active).withdraw(
                                        subject.id(),
                                        &id,
                                        &|| {
                                            conversation.check_release()?;
                                            current()
                                        },
                                    )?;
                                    current()?;
                                    conversation.send(&[
                                        command[0],
                                        command[1],
                                        u8::from(withdrawn),
                                    ])
                                },
                            )
                        })?;
                    }
                    avatar::WRITE | presentation::WRITE_NICKNAME => {
                        self.with(&operation, |owner| {
                            owner.require_current(&operation)?;
                            session.validate(owner.active()?)
                        })?;
                        let incoming = if opcode == avatar::WRITE {
                            avatar::receive(conversation)?
                        } else {
                            conversation.receive()?
                        };
                        self.with(&operation, |owner| {
                            owner.write_profile(
                                &mut session,
                                [command[0], command[1]],
                                incoming,
                                conversation,
                                &operation,
                            )
                        })?;
                    }
                    ekdys_peer::account::announcement::READ => {
                        let body = conversation.receive()?;
                        if body.len() > 160 {
                            return Err("peer_account_protocol");
                        }
                        let ekdys_core::JsonObject(poll): ekdys_core::JsonObject<
                            announcement::Poll,
                        > = serde_json::from_slice(&body).map_err(|_| "peer_account_protocol")?;
                        poll.validate().map_err(|_| "peer_account_protocol")?;
                        self.with(&operation, |owner| {
                            owner.with_active_session(
                                &mut session,
                                &operation,
                                &|_| Ok(()),
                                |active, _, current| {
                                    let delivery = active
                                        .announcements
                                        .as_ref()
                                        .map(|owner| {
                                            owner.poll(
                                                &poll,
                                                &user,
                                                connected,
                                                &mut offered,
                                                current,
                                            )
                                        })
                                        .transpose()?;
                                    let response = announcement::response(
                                        &[command[0], command[1]],
                                        &delivery,
                                    )?;
                                    current()?;
                                    conversation.send(&response)
                                },
                            )
                        })?;
                    }
                    commands::OPEN | commands::CHECK | commands::CLOSE | commands::FOREGROUND => {
                        let request = conversation.receive()?;
                        self.with(&operation, |owner| {
                            owner.with_session(&mut session, &operation, |_, current| {
                                plugins.respond(
                                    [command[0], command[1]],
                                    &request,
                                    conversation,
                                    current,
                                )
                            })
                        })?;
                    }
                    commands::CALL => {
                        let deadline = (Instant::now() + crate::engine::REQUEST_TIMEOUT)
                            .min(conversation.deadline());
                        let header_length = if attachment {
                            protocol::ATTACHMENT_COMMAND_BYTES
                        } else {
                            2
                        };
                        let body;
                        let request = if attachment {
                            &command[header_length..]
                        } else {
                            body = conversation.receive()?;
                            &body
                        };
                        self.with(&operation, |owner| {
                            let reply = owner.with_active_session(
                                &mut session,
                                &operation,
                                &|_| Ok(()),
                                |active, identity, current| {
                                    use ekdys_peer::account::plugins::CallReply;
                                    let mut reply = plugins.call(
                                        request,
                                        attachment,
                                        deadline,
                                        identity,
                                        current,
                                        application.as_mut(),
                                    );
                                    if !attachment && matches!(&reply, CallReply::Read(value)
                                        if value.len() > ekdys_peer::account::plugins::MAX_REPLY_BYTES)
                                    {
                                        return Ok(CallReply::Rejected);
                                    }
                                    if let CallReply::Read(value) | CallReply::Committed(value) =
                                        &mut reply
                                        && super::profile::project_profiles(
                                            value,
                                            Some(active),
                                            None,
                                        )
                                        .is_err()
                                    {
                                        return Ok(match reply {
                                            CallReply::Committed(_) => CallReply::Unknown,
                                            _ => CallReply::Rejected,
                                        });
                                    }
                                    Ok(reply)
                                },
                            )?;
                            let frame = reply.encode(&command[..header_length])?;
                            if attachment {
                                conversation.send_attachment_reply(&frame)
                            } else {
                                conversation.send(&frame)
                            }
                        })?;
                    }
                    _ => unreachable!("validated command"),
                }
                if opcode == 2 {
                    return Ok(());
                }
            }
        })();
        session.logout();
        result
    }
}
