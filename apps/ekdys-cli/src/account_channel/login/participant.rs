//! A scoped administrator participant session for account devices and applications.
use super::*;
use account::{Lease, OpenReply, PluginConnection};
use ekdys_peer::account::management::{Action, Participant, participant_key};
use ekdys_peer::account::{password::UserSelection, plugins::CallReply, presence};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};

struct ParticipantSession<'a> {
    supports_presence: std::cell::Cell<bool>,
    attachment_pages: std::cell::Cell<bool>,
    supports_device_connections: std::cell::Cell<bool>,
    management: crate::server_profile::ManagementClient<'a, 'a>,
    credential: Lease,
    control: &'a Control<'a>,
    attached: Option<([u8; 32], Lease, u64)>,
}

impl ParticipantSession<'_> {
    fn request(&self, action: Participant) -> Result<Value, &'static str> {
        let mut result = None;
        let slot = RefCell::new(&mut result);
        self.management.request(
            Credential::Resume(self.credential.clone()),
            Action::Participant(action),
            self.control,
            |hash| Ok(*hash),
            |bytes, current| {
                current()?;
                **slot.borrow_mut() = Some(
                    ekdys_core::parse_json(
                        std::str::from_utf8(&bytes).map_err(|_| "account_plugin_protocol")?,
                    )
                    .map_err(|_| "account_plugin_protocol")?,
                );
                Ok(())
            },
        )?;
        result.ok_or("account_plugin_protocol")
    }
    fn check(&self) -> Result<(), &'static str> {
        let result = self.request(Participant::Check)?;
        self.attachment_pages.set(result["attachmentPages"] == true);
        self.supports_presence
            .set(result["devices"].as_bool() == Some(true));
        self.supports_device_connections
            .set(result["deviceConnections"].as_bool() == Some(true));
        if result["state"] != "authenticated" {
            return Err("account_unauthorized");
        }
        Ok(())
    }
}
impl PluginConnection for ParticipantSession<'_> {
    fn supports_attachment_pages(&self) -> bool {
        self.attachment_pages.get()
    }
    fn device_presence(
        &mut self,
        platform: Option<presence::Platform>,
    ) -> Result<presence::Listing, &'static str> {
        if !self.supports_presence.get() {
            return Err("account_presence_unavailable");
        }
        let connection_status = self.supports_device_connections.get();
        let mut response = self.request(Participant::Presence {
            platform,
            connection_status,
        })?;
        if response["state"] != "presence" {
            return Err("account_presence_unavailable");
        }
        let listing: presence::Listing = serde_json::from_value(response["listing"].take())
            .map_err(|_| "account_presence_invalid")?;
        listing.validate()?;
        if listing.connection_status.is_some() != connection_status {
            return Err("account_presence_invalid");
        }
        Ok(listing)
    }

    fn device_connection(
        &mut self,
        request: &presence::ConnectionRequest,
    ) -> Result<Option<presence::Connection>, &'static str> {
        if !self.supports_device_connections.get() {
            return Err("account_device_connection_unavailable");
        }
        request.validate()?;
        let mut response = self.request(Participant::Connection {
            request: request.clone(),
        })?;
        let fields = response
            .as_object_mut()
            .ok_or("account_connection_invalid")?;
        if fields.len() != 2 || fields.get("state").and_then(Value::as_str) != Some("connection") {
            return Err("account_connection_invalid");
        }
        let connection: Option<presence::Connection> = serde_json::from_value(
            fields
                .remove("connection")
                .ok_or("account_connection_invalid")?,
        )
        .map_err(|_| "account_connection_invalid")?;
        if let Some(connection) = &connection {
            connection.validate()?;
        }
        Ok(connection)
    }

    fn open_plugin(
        &mut self,
        package: &[u8; 32],
        background: bool,
    ) -> Result<OpenReply<Lease>, &'static str> {
        if self.attached.is_some() {
            return Ok(OpenReply::Denied);
        }
        let reply = self.request(Participant::Open {
            package: encode_hex(package),
            background,
        })?;
        match reply["state"].as_str() {
            Some("denied") => return Ok(OpenReply::Denied),
            Some("package-not-selected") => return Ok(OpenReply::PackageNotSelected),
            _ => {}
        }
        let generation = reply["generation"]
            .as_u64()
            .filter(|n| *n > 0 && reply["state"] == "opened")
            .ok_or("account_plugin_protocol")?;
        let mut lease = Zeroizing::new([0u8; 32]);
        SystemRandom::new()
            .fill(&mut *lease)
            .map_err(|_| "account_workspace_random")?;
        self.attached = Some((*package, lease.clone(), generation));
        Ok(OpenReply::Opened(lease))
    }
    fn close_plugin(&mut self, package: &[u8; 32], lease: &[u8; 32]) -> Result<bool, &'static str> {
        if self
            .attached
            .as_ref()
            .is_some_and(|(digest, id, _)| digest == package && &**id == lease)
        {
            self.attached = None;
            return Ok(true);
        }
        Ok(false)
    }
    fn call_plugin(
        &mut self,
        package: &[u8; 32],
        lease: &[u8; 32],
        value: &str,
        attachment: bool,
    ) -> Result<CallReply, &'static str> {
        let Some((digest, id, generation)) = &self.attached else {
            return Ok(CallReply::Denied);
        };
        if digest != package || &**id != lease {
            return Ok(CallReply::Denied);
        }
        let attachment = attachment && self.supports_attachment_pages();
        let reply = self
            .request(Participant::Call {
                package: encode_hex(package),
                generation: *generation,
                value: value.into(),
                attachment,
            })
            .map_err(|_| "account_plugin_call_unknown")?;
        match reply["state"].as_str() {
            Some("denied") => Ok(CallReply::Denied),
            Some("rejected") => Ok(CallReply::Rejected),
            Some(state @ ("read" | "committed")) => {
                let limit = ekdys_peer::account::plugins::reply_limit(attachment, state == "read");
                let value = Zeroizing::new(
                    reply["value"]
                        .as_str()
                        .filter(|s| s.len() <= limit)
                        .ok_or("account_plugin_call_unknown")?
                        .to_owned(),
                );
                Ok(if state == "read" {
                    CallReply::Read(value)
                } else {
                    CallReply::Committed(value)
                })
            }
            _ => Err("account_plugin_call_unknown"),
        }
    }
}

pub(super) fn run(
    server: &ServerProfile,
    user: &str,
    token: Lease,
    runtime: Option<(&Path, PluginRuntime<'_>)>,
    cipher: &LocalCipher,
    channel: &mut dyn Transport,
) -> Result<(), &'static str> {
    let (authority, deployment) = server
        .password_selection()?
        .ok_or("server_profile_invalid")?;
    let name = LoginName::Subject(UserSelection::new(authority, deployment, user)?);
    let credential = participant_key(&token);
    drop(token);
    let lifetime = live::Lifetime::new(channel.started());
    let channel = RefCell::new(channel);
    let cancelled = || !channel.borrow().peer_is_idle();
    let traffic = ekdys_peer::Traffic::default();
    let control = Control::for_live(&lifetime, &cancelled).with_traffic(&traffic);
    let mut session = ParticipantSession {
        supports_presence: std::cell::Cell::new(false),
        attachment_pages: std::cell::Cell::new(false),
        supports_device_connections: std::cell::Cell::new(false),
        management: server.prepare_management(&name)?,
        control: &control,
        credential,
        attached: None,
    };
    let runtime = runtime
        .map(|(library, runtime)| {
            (runtime.worker_path)().map(|worker| (worker, library, runtime.decisions))
        })
        .transpose()?;
    let store = runtime.as_ref().and_then(|(_, _, decisions)| *decisions);
    let mut workspace = store.map_or_else(Workspace::default, |store| {
        Workspace::with_decisions(store, deployment, user)
    });
    let identity = |sequence: u32, state: &str| json!({"sequence":sequence,"state":state,"role":"user","authentication":"password","authority":authority,"deployment":deployment,"id":user,"traffic":traffic.take_sample()});
    session.check()?;
    deliver(
        &mut **channel.borrow_mut(),
        cipher,
        2,
        &identity(0, "logged-in"),
    )?;
    for sequence in 1..=u32::MAX {
        let raw = request_live(
            &channel,
            cipher,
            &lifetime,
            &mut workspace,
            |workspace, now, heartbeat| {
                if heartbeat {
                    session.check()?;
                }
                workspace.sweep(&mut session, now)
            },
        )?;
        let command = parse_request::<Command>(&raw)?;
        if command.sequence() != sequence {
            return Err("server_request_invalid");
        }
        let attachment = command.prepare(&mut workspace, &mut session)?;
        match command {
            Command::Workspace {
                request: ekdys_core::JsonObject(request),
                ..
            } => {
                let current = || control.check();
                let mut account =
                    account::Account::new(&mut session, user, &current, Some(&traffic), attachment);
                let plugins = runtime.as_ref().map(|(worker, library, _)| {
                    (worker.as_path(), account::Packages::Installed(library))
                });
                let result =
                    workspace.handle(request, u64::from(sequence), &mut account, plugins)?;
                let mut reply = identity(sequence, "workspace");
                reply["workspace"] = result.receipt(u64::from(sequence), &workspace, &account);
                // Requests use independently authenticated TLS exchanges; there is no idle network socket.
                account.delivery(deliver(&mut **channel.borrow_mut(), cipher, 2, &reply))?;
            }
            Command::Whoami { .. } => {
                session.check()?;
                deliver(
                    &mut **channel.borrow_mut(),
                    cipher,
                    2,
                    &identity(sequence, "logged-in"),
                )?;
            }
            Command::Logout { .. } => {
                workspace.close(&mut session)?;
                return deliver(
                    &mut **channel.borrow_mut(),
                    cipher,
                    2,
                    &identity(sequence, "logged-out"),
                );
            }
            _ => return Err("server_request_invalid"),
        }
    }
    Err("account_session_expired")
}
