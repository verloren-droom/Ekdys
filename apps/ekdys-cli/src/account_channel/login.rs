//! Private structured frontend. The device signing key stays with its caller.
use super::{Transport, WorkerPath, server_frames::*};
use crate::gui::account::{self, Workspace};
use crate::{
    server_channel::LocalCipher,
    server_profile::{Control, ServerProfile},
};
use ekdys_core::encoding::{encode_hex, parse_hex};
#[cfg(unix)]
use ekdys_package::Package;
#[cfg(unix)]
use ekdys_peer::account::plugins::CallReply;
use ekdys_peer::account::{
    avatar, live,
    password::{Credential, LoginName},
    profile,
    session::{AccountSession, MAX_COMMANDS},
};
use serde::Deserialize;
use std::cell::{Cell, RefCell};
use std::time::Instant;
use std::{io, path::Path};
use zeroize::Zeroizing;
mod participant;
#[cfg(unix)]
mod plugins;
#[cfg(unix)]
mod registry;
#[cfg(test)]
mod tests;
#[cfg(unix)]
pub use registry::run_registered;
#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Command {
    Whoami {
        sequence: u32,
    },
    Logout {
        sequence: u32,
    },
    Profile {
        sequence: u32,
    },
    Announcement {
        sequence: u32,
        poll: ekdys_core::JsonObject<ekdys_peer::account::announcement::Poll>,
    },
    WithdrawAvatar {
        sequence: u32,
        submission: String,
    },
    SetAvatar {
        sequence: u32,
    },
    ReplacePassword {
        sequence: u32,
        #[serde(deserialize_with = "secret_text")]
        password: Zeroizing<String>,
        #[serde(default, rename = "newPassword", deserialize_with = "optional_secret")]
        new_password: Option<Zeroizing<String>>,
    },
    SetNickname {
        sequence: u32,
        #[serde(deserialize_with = "secret_text")]
        nickname: Zeroizing<String>,
    },
    #[cfg(unix)]
    PluginProfile {
        sequence: u32,
        plugin: String,
        widget_id: u64,
        #[serde(deserialize_with = "secret_text")]
        lease: Zeroizing<String>,
    },
    #[cfg(unix)]
    PluginCall {
        sequence: u32,
        plugin: String,
        widget_id: u64,
        #[serde(deserialize_with = "secret_text")]
        lease: Zeroizing<String>,
        #[serde(deserialize_with = "secret_text")]
        value: Zeroizing<String>,
    },
    #[cfg(unix)]
    PluginOpen {
        sequence: u32,
        package: String,
        sha256: String,
        widget_id: u64,
        background: bool,
    },
    #[cfg(unix)]
    PluginCheck {
        sequence: u32,
        plugin: String,
        widget_id: u64,
        #[serde(deserialize_with = "secret_text")]
        lease: Zeroizing<String>,
    },
    #[cfg(unix)]
    PluginClose {
        sequence: u32,
        plugin: String,
        widget_id: u64,
        #[serde(deserialize_with = "secret_text")]
        lease: Zeroizing<String>,
    },
    #[cfg(unix)]
    PluginForeground {
        sequence: u32,
        foreground: bool,
    },
    Workspace {
        sequence: u32,
        request: ekdys_core::JsonObject<account::Request>,
    },
}

impl Command {
    fn prepare(
        &self,
        workspace: &mut Workspace<'_>,
        session: &mut dyn account::PluginConnection,
    ) -> Result<bool, &'static str> {
        if matches!(self, Self::Whoami { .. }) {
            workspace.sweep(session, Instant::now())?;
        } else {
            workspace.expire(session)?;
        }
        Ok(
            matches!(self, Self::Workspace { request: ekdys_core::JsonObject(request), .. }
            if workspace.is_attachment(request)),
        )
    }

    fn sequence(&self) -> u32 {
        match self {
            Self::Whoami { sequence }
            | Self::Logout { sequence }
            | Self::Profile { sequence }
            | Self::SetNickname { sequence, .. }
            | Self::Announcement { sequence, .. }
            | Self::WithdrawAvatar { sequence, .. }
            | Self::SetAvatar { sequence }
            | Self::ReplacePassword { sequence, .. }
            | Self::Workspace { sequence, .. } => *sequence,
            #[cfg(unix)]
            Self::PluginProfile { sequence, .. }
            | Self::PluginCall { sequence, .. }
            | Self::PluginOpen { sequence, .. }
            | Self::PluginCheck { sequence, .. }
            | Self::PluginClose { sequence, .. }
            | Self::PluginForeground { sequence, .. } => *sequence,
        }
    }
}

#[cfg(unix)]
#[derive(serde::Serialize)]
struct PluginCallReceipt<'a> {
    #[serde(flatten)]
    identity: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<&'a str>,
}

struct Identity<'a> {
    authority: &'a str,
    deployment: &'a str,
    generation: Option<&'a str>,
}

enum Login<'a> {
    Public {
        profile: &'a ServerProfile,
        selection: LoginName<'a>,
        credential: Credential,
        library: Option<&'a Path>,
        decisions: Option<&'a dyn account::Decisions>,
    },
    #[cfg(unix)]
    Registry(registry::RegisteredLogin<'a>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublicLogin<'a> {
    user: &'a str,
    #[serde(default, deserialize_with = "optional_secret")]
    password: Option<Zeroizing<String>>,
    #[serde(default, deserialize_with = "optional_secret")]
    remember: Option<Zeroizing<String>>,
    #[serde(default, deserialize_with = "optional_secret")]
    resume: Option<Zeroizing<String>>,
    profile: String,
    connection_sha256: &'a str,
    #[serde(default)]
    library: Option<String>,
}

/// A validated selection and credentials for one private login.
pub struct PreparedLogin {
    server: ServerProfile,
    user: String,
    credential: Credential,
    library: Option<String>,
}

/// Dependencies supplied by a trusted adapter for an installed plugin library.
pub struct PluginRuntime<'a> {
    pub worker_path: WorkerPath,
    pub decisions: Option<&'a dyn account::Decisions>,
}

impl PreparedLogin {
    pub fn read(
        expected: &str,
        cipher: &LocalCipher,
        channel: &mut dyn Transport,
    ) -> Result<Self, &'static str> {
        let payload = request(channel, cipher)?;
        let request = parse_request::<PublicLogin<'_>>(&payload)?;
        let server =
            selected_public_profile(&request.profile, request.connection_sha256, expected)?;
        let library = request.library;
        if library
            .as_deref()
            .map(Path::new)
            .is_some_and(|path| !path.is_absolute() || path.file_name().is_none())
        {
            return Err("plugin_library_path_invalid");
        }
        server
            .password_selection()?
            .ok_or("server_profile_invalid")?;
        let credential = Credential::from_public(
            request
                .password
                .as_ref()
                .map(|value| ekdys_peer::account::password::user_password(value.as_str()))
                .transpose()?,
            request.remember,
            request.resume,
            false,
        )?;
        Ok(Self {
            server,
            user: request.user.to_owned(),
            credential,
            library,
        })
    }

    pub fn library(&self) -> Option<&Path> {
        self.library.as_deref().map(Path::new)
    }

    pub fn run(
        self,
        runtime: Option<PluginRuntime<'_>>,
        cipher: &LocalCipher,
        channel: &mut dyn Transport,
    ) -> Result<(), &'static str> {
        let library = self.library.as_deref().map(Path::new);
        if library.is_some() != runtime.is_some() {
            return Err("plugin_library_path_invalid");
        }
        let credential = self.credential;
        let server = &self.server;
        let user = &self.user;
        let (authority, deployment) = server
            .password_selection()?
            .ok_or("server_profile_invalid")?;
        if server.administrator_profile() {
            let Credential::Resume(token) = credential else {
                return Err("account_workspace_unavailable");
            };
            return participant::run(server, user, token, library.zip(runtime), cipher, channel);
        }
        run_login(
            Identity {
                authority,
                deployment,
                generation: None,
            },
            Login::Public {
                profile: server,
                selection: LoginName::parse(authority, deployment, user)?,
                credential,
                library,
                decisions: runtime.as_ref().and_then(|runtime| runtime.decisions),
            },
            runtime.map(|runtime| runtime.worker_path),
            cipher,
            channel,
        )
    }
}

fn run_login(
    identity: Identity<'_>,
    #[cfg_attr(not(unix), allow(unused_mut))] mut login: Login<'_>,
    worker_path: Option<WorkerPath>,
    cipher: &LocalCipher,
    channel: &mut dyn Transport,
) -> Result<(), &'static str> {
    let Identity {
        authority,
        deployment,
        generation,
    } = identity;
    let (password_mode, live, library, decisions) = match &login {
        Login::Public {
            library, decisions, ..
        } => (true, true, *library, *decisions),
        #[cfg(unix)]
        Login::Registry(login) => (login.password, login.live, None, None),
    };
    let lifetime = live.then(|| live::Lifetime::new(channel.started()));
    // Only expected local reads suspend the idle observer. EOF/errors still
    // terminate those reads on the original deadline; networking remains idle.
    let reading = Cell::new(false);
    let deadline = channel.deadline();
    let channel = RefCell::new(channel);
    let cancelled = || !reading.get() && !channel.borrow().peer_is_idle();
    let traffic = ekdys_peer::Traffic::default();
    let control = match lifetime.as_ref() {
        Some(lifetime) => Control::for_live(lifetime, &cancelled),
        None => Control::new(deadline, &cancelled),
    };
    let control = if password_mode {
        control.with_traffic(&traffic)
    } else {
        control
    };
    #[cfg(unix)]
    let (registry, target) = match &mut login {
        Login::Registry(login) => (Some(login.open(&control)?), login.target),
        Login::Public { .. } => (None, None),
    };
    #[cfg(unix)]
    let registry_login = registry.is_some();
    #[cfg(not(unix))]
    let registry_login = false;
    let public_login = !registry_login;
    let identity_with_traffic = |mut value: serde_json::Value| {
        if password_mode {
            value["traffic"] = serde_json::json!(traffic.take_sample());
        }
        value
    };
    let deliver_identity = |value: serde_json::Value| {
        deliver(
            &mut **channel.borrow_mut(),
            cipher,
            2,
            &identity_with_traffic(value),
        )
    };
    let rotation = ekdys_peer::account::rotation::Confirmation::default();
    let replacement = RefCell::new(None);
    let operation = |user: &str,
                     session: &mut AccountSession<'_, '_, '_>,
                     current: &dyn Fn() -> Result<(), &'static str>| {
        let identity = |sequence: u32, state: &str| {
            let mut identity = serde_json::json!({
                "sequence":sequence, "state":state, "id":user, "role":"user",
                "authority":authority, "deployment":deployment,
            });
            if let Some(generation) = generation {
                identity["deviceGeneration"] = generation.into();
            } else {
                identity["authentication"] = "password".into();
            }
            identity
        };
        let deliver_profile = |sequence: u32, state: &str, value: profile::Profile| {
            let mut reply = identity(sequence, state);
            reply["present"] = value.pixels.is_some().into();
            reply["nickname"] = value.nickname.as_str().into();
            if let Some(status) = value.moderation {
                reply["moderation"] =
                    serde_json::to_value(status).map_err(|_| "account_profile_invalid")?;
            }
            if let Some(mailbox) = value.mailbox {
                reply["mailbox"] = mailbox.as_str().into();
            }
            deliver_identity(reply)?;
            if let Some(pixels) = value.pixels {
                deliver_bytes(&mut **channel.borrow_mut(), cipher, 2, pixels)?;
            }
            Ok(())
        };
        current()?;
        reading.set(true);
        deliver_identity(identity(0, "logged-in"))?;
        #[cfg(unix)]
        let mut plugin_sessions = plugins::PluginSessions::new();
        let worker = worker_path
            .filter(|_| lifetime.is_some())
            .map(|resolve| resolve())
            .transpose()?;
        let mut workspace = decisions.map_or_else(Workspace::default, |store| {
            Workspace::with_decisions(store, deployment, user)
        });
        let mut plugin_mode = None;
        let last_sequence = if lifetime.is_some() {
            u32::MAX
        } else {
            u32::from(MAX_COMMANDS)
        };
        for sequence in 1..=last_sequence {
            let payload = if let Some(lifetime) = lifetime.as_ref() {
                request_live(
                    &channel,
                    cipher,
                    lifetime,
                    &mut workspace,
                    |workspace, now, heartbeat| {
                        current()?;
                        workspace.sweep(session, now)?;
                        if heartbeat {
                            session.whoami()?;
                        }
                        current()
                    },
                )?
            } else {
                request(&mut **channel.borrow_mut(), cipher)?
            };
            let command = parse_request::<Command>(&payload)?;
            if command.sequence() != sequence {
                return Err("server_request_invalid");
            }
            let pixels = if matches!(command, Command::SetAvatar { .. }) {
                if lifetime.is_none() {
                    return Err("server_request_invalid");
                }
                let pixels = request(&mut **channel.borrow_mut(), cipher)?;
                avatar::validate(&pixels)?;
                Some(pixels)
            } else {
                None
            };
            reading.set(false);
            current()?;
            if password_mode {
                traffic.restart();
            }
            let attachment = command.prepare(&mut workspace, session)?;
            let mode = match command {
                Command::Workspace {
                    request:
                        ekdys_core::JsonObject(
                            account::Request::Presence { .. } | account::Request::Connection { .. },
                        ),
                    ..
                } => None,
                Command::Workspace { .. } => Some(true),
                #[cfg(unix)]
                Command::PluginProfile { .. }
                | Command::PluginCall { .. }
                | Command::PluginOpen { .. }
                | Command::PluginCheck { .. }
                | Command::PluginClose { .. }
                | Command::PluginForeground { .. } => Some(false),
                _ => None,
            };
            if let Some(mode) = mode
                && *plugin_mode.get_or_insert(mode) != mode
            {
                reading.set(true);
                deliver_identity(identity(sequence, "plugin-mode-conflict"))?;
                continue;
            }
            match command {
                Command::Logout { .. } => {
                    workspace.close(session)?;
                    #[cfg(unix)]
                    drop(plugin_sessions);
                    session.logout()?;
                    return Ok(identity(sequence, "logged-out"));
                }
                Command::ReplacePassword {
                    password,
                    new_password,
                    ..
                } if public_login => {
                    let subject = user
                        .strip_prefix("user:")
                        .and_then(parse_hex)
                        .ok_or("server_request_invalid")?;
                    let old_password = ekdys_peer::account::password::user_password(&password)?;
                    let receipt = session.replace_password(
                        subject,
                        &old_password,
                        new_password.as_ref().map(|value| value.as_str()),
                        &rotation,
                    )?;
                    if let Some(receipt) = receipt {
                        *replacement.borrow_mut() = Some(receipt);
                        return Ok(identity(sequence, "password-replaced"));
                    }
                    current()?;
                    reading.set(true);
                    deliver_identity(identity(sequence, "password-rejected"))?;
                }
                Command::Whoami { .. } => {
                    session.whoami()?;
                    current()?;
                    reading.set(true);
                    deliver_identity(identity(sequence, "logged-in"))?;
                }
                Command::Announcement {
                    poll: ekdys_core::JsonObject(poll),
                    ..
                } if password_mode => {
                    let notice = session.announcement(&poll)?;
                    current()?;
                    let mut response = identity(sequence, "announcement");
                    response["announcement"] =
                        serde_json::to_value(notice).map_err(|_| "announcement_invalid")?;
                    reading.set(true);
                    deliver_identity(response)?;
                }
                Command::Profile { .. } if lifetime.is_some() => {
                    let value = session.profile()?;
                    current()?;
                    reading.set(true);
                    deliver_profile(sequence, "profile", value)?;
                }
                Command::SetNickname { nickname, .. } if lifetime.is_some() => {
                    let accepted = session.set_nickname(&nickname)?;
                    let result = (|| {
                        current()?;
                        reading.set(true);
                        let mut reply = identity(sequence, "nickname");
                        reply["accepted"] = accepted.into();
                        deliver_identity(reply)
                    })();
                    if accepted {
                        result.map_err(|_| "account_nickname_unknown")?;
                    } else {
                        result?;
                    }
                }
                #[cfg(unix)]
                Command::PluginProfile {
                    plugin,
                    widget_id,
                    lease,
                    ..
                } if lifetime.is_some() && registry_login => {
                    let value = plugin_sessions.profile(session, &plugin, widget_id, &lease)?;
                    current()?;
                    reading.set(true);
                    if let Some(value) = value {
                        deliver_profile(sequence, "plugin-profile", value)?;
                    } else {
                        deliver_identity(identity(sequence, "plugin-denied"))?;
                    }
                }
                Command::WithdrawAvatar { submission, .. } if lifetime.is_some() => {
                    let id = ekdys_core::encoding::parse_hex(&submission)
                        .ok_or("account_profile_invalid")?;
                    let accepted = session.withdraw_avatar(&id)?;
                    current()?;
                    reading.set(true);
                    let mut reply = identity(sequence, "avatar-withdrawal");
                    reply["accepted"] = accepted.into();
                    deliver_identity(reply).map_err(|_| "account_avatar_unknown")?;
                }
                Command::SetAvatar { .. } => {
                    let published = session.set_avatar(&pixels.ok_or("server_request_invalid")?)?;
                    let result = (|| {
                        current()?;
                        reading.set(true);
                        let mut reply = identity(sequence, "avatar-submitted");
                        reply["published"] = published.into();
                        deliver_identity(reply)
                    })();
                    result.map_err(|_: &'static str| "account_avatar_unknown")?;
                }
                Command::Workspace {
                    request: ekdys_core::JsonObject(request),
                    ..
                } if lifetime.is_some() => {
                    #[cfg(unix)]
                    let shares_connection = |package: &Package| {
                        registry
                            .as_ref()
                            .ok_or("server_request_invalid")?
                            .shares_account_connection(
                                package,
                                target.map(registry::Target::package),
                                &control,
                            )
                    };
                    let plugins = worker.as_deref().and_then(|worker| {
                        if let Some(path) = library {
                            return Some((worker, account::Packages::Installed(path)));
                        }
                        #[cfg(unix)]
                        if registry_login {
                            return Some((worker, account::Packages::Registry(&shares_connection)));
                        }
                        None
                    });
                    let mut account = account::Account::new(
                        session,
                        user,
                        current,
                        library.map(|_| &traffic),
                        attachment,
                    );
                    let delivered = (|| {
                        let result = workspace.handle(
                            request,
                            u64::from(sequence),
                            &mut account,
                            plugins,
                        )?;
                        current()?;
                        let mut reply = identity(sequence, "workspace");
                        reply["workspace"] =
                            result.receipt(u64::from(sequence), &workspace, &account);
                        reading.set(true);
                        deliver_identity(reply)
                    })();
                    account.delivery(delivered)?;
                }
                #[cfg(unix)]
                Command::PluginCall {
                    plugin,
                    widget_id,
                    lease,
                    value,
                    ..
                } if lifetime.is_some() && registry_login => {
                    let reply =
                        plugin_sessions.call(session, &plugin, widget_id, &lease, &value)?;
                    let (state, projection) = match &reply {
                        CallReply::Denied => ("plugin-denied", None),
                        CallReply::Rejected => ("plugin-rejected", None),
                        CallReply::Read(value) => ("plugin-read", Some(value.as_str())),
                        CallReply::Committed(value) => ("plugin-committed", Some(value.as_str())),
                        CallReply::Unknown => ("plugin-unknown", None),
                    };
                    let delivered = (|| {
                        current()?;
                        let mut reply = identity(sequence, state);
                        let sample = traffic.take_sample();
                        plugin_sessions.record_traffic(&plugin, widget_id, &lease, &sample);
                        reply["traffic"] = serde_json::json!(sample);
                        let receipt = PluginCallReceipt {
                            identity: reply,
                            value: projection,
                        };
                        reading.set(true);
                        deliver(&mut **channel.borrow_mut(), cipher, 2, &receipt)
                    })();
                    match reply {
                        CallReply::Committed(_) | CallReply::Unknown => {
                            delivered.map_err(|_| "account_plugin_call_unknown")?;
                        }
                        _ => delivered?,
                    }
                }
                #[cfg(unix)]
                Command::PluginOpen {
                    package,
                    sha256,
                    widget_id,
                    background,
                    ..
                } if lifetime.is_some() && registry_login => {
                    let expected = parse_hex::<32>(&sha256);
                    let directory = Path::new(&package);
                    let candidate = if expected.is_some() && directory.is_absolute() {
                        Package::read(directory).ok()
                    } else {
                        None
                    };
                    let lease = if let Some(candidate) = candidate
                        && Some(*candidate.sha256()) == expected
                        && registry
                            .as_ref()
                            .ok_or("server_request_invalid")?
                            .shares_account_connection(
                                &candidate,
                                target.map(registry::Target::package),
                                &control,
                            )? {
                        plugin_sessions.open(session, &candidate, widget_id, background)?
                    } else {
                        None
                    };
                    current()?;
                    let mut reply = identity(
                        sequence,
                        if lease.is_some() {
                            "plugin-open"
                        } else {
                            "plugin-denied"
                        },
                    );
                    if let Some(lease) = lease {
                        reply["lease"] = lease.as_str().into();
                    }
                    reading.set(true);
                    deliver_identity(reply)?;
                }
                #[cfg(unix)]
                Command::PluginCheck {
                    ref plugin,
                    widget_id,
                    ref lease,
                    ..
                }
                | Command::PluginClose {
                    ref plugin,
                    widget_id,
                    ref lease,
                    ..
                } if lifetime.is_some() && registry_login => {
                    let close = matches!(command, Command::PluginClose { .. });
                    let accepted =
                        plugin_sessions.use_lease(session, plugin, widget_id, lease, close)?;
                    current()?;
                    let state = match (accepted, close) {
                        (true, true) => "plugin-closed",
                        (true, false) => "plugin-current",
                        (false, _) => "plugin-denied",
                    };
                    let mut reply = identity(sequence, state);
                    if accepted
                        && !close
                        && let Some(sample) = plugin_sessions.traffic(plugin, widget_id, lease)
                    {
                        reply["pluginTraffic"] = serde_json::json!(sample);
                    }
                    reading.set(true);
                    deliver_identity(reply)?;
                }
                #[cfg(unix)]
                Command::PluginForeground { foreground, .. }
                    if lifetime.is_some() && registry_login =>
                {
                    plugin_sessions.foreground(session, foreground)?;
                    current()?;
                    reading.set(true);
                    deliver_identity(identity(sequence, "plugin-foreground"))?;
                }
                _ => return Err("server_request_invalid"),
            }
        }
        Err("peer_account_logout_required")
    };
    let finished = |value: serde_json::Value, current: &dyn Fn() -> Result<(), &'static str>| {
        current()?;
        reading.set(true);
        current()?;
        deliver_identity(value)?;
        if let Some(receipt) = replacement.borrow_mut().take() {
            let mut body = Zeroizing::new(Vec::with_capacity(320));
            receipt.deliver(&mut *body)?;
            current()?;
            deliver_bytes(&mut **channel.borrow_mut(), cipher, 2, body)?;
        }
        Ok(())
    };
    let result = match login {
        Login::Public {
            profile,
            selection,
            credential,
            ..
        } => profile.login_public_account(
            &selection,
            credential,
            &control,
            |session, selected, current| {
                operation(
                    &ekdys_core::encoding::encode_user_id(&selected.user),
                    session,
                    current,
                )
            },
            finished,
        ),
        #[cfg(unix)]
        Login::Registry(login) => login.connect(
            registry.as_ref().ok_or("server_request_invalid")?,
            &control,
            |message| {
                control.check()?;
                reading.set(true);
                let mut channel = channel.borrow_mut();
                deliver(
                    &mut **channel,
                    cipher,
                    1,
                    &serde_json::json!({"message":encode_hex(message)}),
                )?;
                let mut signature = [0; 64];
                channel.read_exact(&mut signature).map_err(input_error)?;
                drop(channel);
                reading.set(false);
                control.check()?;
                Ok(signature)
            },
            operation,
            finished,
        ),
    };
    #[cfg(unix)]
    let result = match registry {
        Some(registry) => registry::close(registry, result),
        None => result,
    };
    rotation.result(result)
}

fn request_live<'a>(
    channel: &RefCell<&mut dyn Transport>,
    cipher: &LocalCipher,
    lifetime: &live::Lifetime,
    workspace: &mut Workspace<'a>,
    mut idle: impl FnMut(&mut Workspace<'a>, Instant, bool) -> Result<(), &'static str>,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut heartbeat = Instant::now() + live::HEARTBEAT;
    loop {
        let mut length = [0; 4];
        let mut input = channel.borrow_mut();
        input.set_deadline(lifetime.end().min(workspace.wake_at(heartbeat)));
        match input.read_exact(&mut length[..1]) {
            Ok(()) => {
                lifetime.step();
                input.set_deadline(lifetime.deadline());
                input.read_exact(&mut length[1..]).map_err(input_error)?;
                return request_body(&mut **input, cipher, length);
            }
            Err(error)
                if error.kind() == io::ErrorKind::TimedOut && Instant::now() < lifetime.end() =>
            {
                lifetime.step();
                input.set_deadline(lifetime.deadline());
                // Releasing leases may observe the channel for cancellation.
                drop(input);
                let now = Instant::now();
                let due = now >= heartbeat;
                idle(workspace, now, due)?;
                if due {
                    // Use the same origin as the workspace sweep so an idle
                    // account and its remembered grants share the next wake.
                    heartbeat = now + live::HEARTBEAT;
                }
            }
            Err(error) => return Err(input_error(error)),
        }
    }
}
