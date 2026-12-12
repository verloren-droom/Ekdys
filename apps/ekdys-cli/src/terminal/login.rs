//! Private structured frontend. The device signing key stays with its caller.
use super::{
    account_transport::{Transport, with_decisions},
    server_frames::*,
};
use ekdys_cli::gui::account::{self, Workspace};
#[cfg(unix)]
use ekdys_cli::servers::{DeviceLogin, HostPasswordLogin, PluginAccountTarget};
#[cfg(unix)]
use ekdys_cli::servers::{Registry, RegistryKey};
use ekdys_cli::{
    server_channel::LocalCipher,
    server_profile::{Control, ServerProfile},
};
use ekdys_core::encoding::{encode_hex, parse_hex};
#[cfg(unix)]
use ekdys_package::Package;
#[cfg(unix)]
use ekdys_peer::account::{DeviceSelection, password::UserSelection, plugins::CallReply};
use ekdys_peer::account::{
    avatar, live,
    password::{Credential, LoginName},
    profile,
    session::{AccountSession, MAX_ATTACHMENT_CALLS, MAX_COMMANDS},
};
use serde::Deserialize;
use std::cell::{Cell, RefCell};
use std::time::Instant;
use std::{io, path::Path};
use zeroize::Zeroizing;
mod participant;
#[cfg(unix)]
mod plugins;
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
enum LoginRequest {
    #[serde(skip_deserializing)]
    Public {
        authority: String,
        deployment: String,
        user: String,
        credential: Credential,
    },
    #[cfg(unix)]
    #[serde(rename = "login")]
    Device {
        package: String,
        instance: String,
        authority: String,
        deployment: String,
        user: String,
        generation: String,
        device_key: String,
        #[serde(deserialize_with = "secret_text")]
        chain: Zeroizing<String>,
        #[serde(deserialize_with = "secret_text")]
        key: Zeroizing<String>,
    },
    #[cfg(unix)]
    Password {
        authority: String,
        deployment: String,
        user: String,
        #[serde(deserialize_with = "secret_text")]
        password: Zeroizing<String>,
        #[serde(default, deserialize_with = "nonempty_secret")]
        chain: Option<Zeroizing<String>>,
        #[serde(default, deserialize_with = "nonempty_secret")]
        key: Option<Zeroizing<String>>,
        #[serde(default)]
        target: Option<ekdys_core::JsonObject<Override>>,
    },
}

#[cfg(unix)]
fn nonempty_secret<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Zeroizing<String>>, D::Error> {
    let value = secret_text(deserializer)?;
    if value.is_empty() {
        return Err(serde::de::Error::custom("empty TLS identity"));
    }
    Ok(Some(value))
}
#[cfg(unix)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Override {
    package: String,
    connection_sha256: String,
}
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
    fn is_attachment(&self, workspace: &Workspace<'_>) -> bool {
        match self {
            Self::Workspace {
                request: ekdys_core::JsonObject(request),
                ..
            } => workspace.is_attachment_request(request),
            _ => false,
        }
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
struct CommandBudget {
    regular: u8,
    attachments: u16,
}

impl CommandBudget {
    fn new(regular: u8) -> Self {
        Self {
            regular,
            attachments: MAX_ATTACHMENT_CALLS,
        }
    }

    fn admit(
        &mut self,
        command: &Command,
        workspace: &Workspace<'_>,
    ) -> Result<bool, &'static str> {
        if command.is_attachment(workspace) {
            if let Some(remaining) = self.attachments.checked_sub(1) {
                self.attachments = remaining;
                return Ok(true);
            }
            return Ok(false);
        }
        self.regular = self
            .regular
            .checked_sub(1)
            .ok_or("peer_account_logout_required")?;
        Ok(true)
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

enum Authentication<'a> {
    Public(LoginName<'a>, Credential),
    #[cfg(unix)]
    Device(DeviceSelection),
    #[cfg(unix)]
    Password(UserSelection, Credential),
}

enum Location<'a> {
    #[cfg(unix)]
    Registry {
        path: &'a Path,
        profile: &'a str,
        expected: &'a str,
        key: RegistryKey,
    },
    Public(
        &'a ServerProfile,
        Option<&'a Path>,
        Option<&'a dyn account::Decisions>,
    ),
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

pub(super) fn open(protected: bool, expected: &str) -> Result<(), &'static str> {
    with_public_channel(expected, |cipher, channel| {
        run_public(protected, expected, cipher, channel)
    })
}

fn run_public(
    protected: bool,
    expected: &str,
    cipher: &LocalCipher,
    channel: &mut dyn Transport,
) -> Result<(), &'static str> {
    let payload = request(channel, cipher)?;
    let request = parse_request::<PublicLogin<'_>>(&payload)?;
    let server = selected_public_profile(&request.profile, request.connection_sha256, expected)?;
    let library = request.library.as_deref().map(Path::new);
    if library.is_some_and(|path| !path.is_absolute() || path.file_name().is_none()) {
        return Err("plugin_library_path_invalid");
    }
    let (authority, deployment) = server
        .password_selection()?
        .ok_or("server_profile_invalid")?;
    let login = LoginRequest::Public {
        authority: authority.into(),
        deployment: deployment.into(),
        user: request.user.into(),
        credential: Credential::from_public(
            request
                .password
                .as_ref()
                .map(|value| ekdys_peer::account::password::user_password(value.as_str()))
                .transpose()?,
            request.remember,
            request.resume,
            false,
        )?,
    };
    drop(payload);
    with_decisions(protected, library, |store| {
        if server.administrator_profile() {
            let LoginRequest::Public {
                user,
                credential: Credential::Resume(token),
                ..
            } = login
            else {
                return Err("account_workspace_unavailable");
            };
            return participant::run(
                &server,
                &user,
                token,
                library.ok_or("plugin_library_path_invalid")?,
                store,
                cipher,
                channel,
            );
        }
        run_login(
            "connect-account",
            Location::Public(&server, library, store),
            login,
            cipher,
            channel,
        )
    })
}

#[cfg(unix)]
pub(super) fn run(
    mode: &str,
    path: &Path,
    profile: &str,
    expected: &str,
    key: RegistryKey,
    cipher: &LocalCipher,
    channel: &mut dyn Transport,
) -> Result<(), &'static str> {
    let payload = request(channel, cipher)?;
    let login = parse_request::<LoginRequest>(&payload)?;
    drop(payload);
    run_login(
        mode,
        Location::Registry {
            path,
            profile,
            expected,
            key,
        },
        login,
        cipher,
        channel,
    )
}

fn run_login(
    mode: &str,
    location: Location<'_>,
    login: LoginRequest,
    cipher: &LocalCipher,
    channel: &mut dyn Transport,
) -> Result<(), &'static str> {
    let password_mode = mode != "login";
    let lifetime = (mode == "connect-account").then(|| live::Lifetime::new(channel.started()));
    #[cfg(unix)]
    let (
        plugin,
        authority,
        deployment,
        user,
        generation,
        device_key,
        password,
        chain,
        tls_key,
        target,
    ) = match login {
        LoginRequest::Public {
            authority,
            deployment,
            user,
            credential,
        } => (
            None,
            authority,
            deployment,
            user,
            None,
            None,
            Some(credential),
            Zeroizing::default(),
            Zeroizing::default(),
            None,
        ),
        LoginRequest::Device {
            package,
            instance,
            authority,
            deployment,
            user,
            generation,
            device_key,
            chain,
            key,
        } if !password_mode => (
            Some((package, instance)),
            authority,
            deployment,
            user,
            Some(generation),
            Some(device_key),
            None,
            chain,
            key,
            None,
        ),
        LoginRequest::Password {
            authority,
            deployment,
            user,
            password,
            chain,
            key,
            target,
        } if password_mode
            && (target.is_none() || (lifetime.is_some() && chain.is_some()))
            && chain.is_some() == key.is_some() =>
        {
            (
                None,
                authority,
                deployment,
                user,
                None,
                None,
                Some(Credential::Password(password)),
                chain.unwrap_or_default(),
                key.unwrap_or_default(),
                target.map(|ekdys_core::JsonObject(target)| target),
            )
        }
        _ => return Err("server_request_invalid"),
    };
    #[cfg(windows)]
    let LoginRequest::Public {
        authority,
        deployment,
        user,
        credential,
    } = login;
    #[cfg(windows)]
    let generation: Option<String> = None;
    #[cfg(windows)]
    let authentication = Authentication::Public(
        LoginName::parse(&authority, &deployment, &user)?,
        credential,
    );
    #[cfg(unix)]
    let authentication = if let Some(password) = password {
        match &location {
            Location::Public(..) => {
                Authentication::Public(LoginName::parse(&authority, &deployment, &user)?, password)
            }
            #[cfg(unix)]
            Location::Registry { .. } => Authentication::Password(
                UserSelection::new(&authority, &deployment, &user)?,
                password,
            ),
        }
    } else {
        Authentication::Device(DeviceSelection::new(
            &authority,
            &deployment,
            &user,
            generation.as_deref().ok_or("server_request_invalid")?,
            device_key.as_deref().ok_or("server_request_invalid")?,
        )?)
    };
    #[cfg(unix)]
    let package = plugin
        .map(|(path, instance)| Package::read(Path::new(&path)).map(|package| (package, instance)))
        .transpose()?;
    #[cfg(unix)]
    let override_package = target
        .as_ref()
        .map(|target| {
            if !Path::new(&target.package).is_absolute()
                || parse_hex::<32>(&target.connection_sha256).is_none()
            {
                return Err("server_binding_invalid");
            }
            Package::read(Path::new(&target.package))
        })
        .transpose()?;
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
    let (registry, public, library, decisions) = match location {
        Location::Registry {
            path,
            profile,
            expected,
            key,
        } => (
            Some(Registry::open(path, profile, expected, key, &control)?),
            None,
            None,
            None,
        ),
        Location::Public(server, library, decisions) => (None, Some(server), library, decisions),
    };
    #[cfg(unix)]
    let registry_login = registry.is_some();
    #[cfg(windows)]
    let Location::Public(public, library, decisions) = location;
    #[cfg(windows)]
    let (public, registry_login) = (Some(public), false);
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
            if let Some(generation) = &generation {
                identity["deviceGeneration"] = generation.as_str().into();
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
        let limit = if lifetime.is_some() {
            live::MAX_COMMANDS
        } else {
            MAX_COMMANDS
        };
        #[cfg(unix)]
        let mut plugin_sessions = plugins::PluginSessions::new();
        let worker = (lifetime.is_some() && (registry_login || library.is_some()))
            .then(crate::terminal::execution::worker_path)
            .transpose()?;
        let mut workspace = decisions.map_or_else(Workspace::default, |store| {
            Workspace::with_decisions(store, &deployment, user)
        });
        let mut plugin_mode = None;
        let mut budget = CommandBudget::new(limit);
        let last_sequence = if lifetime.is_some() {
            u32::MAX
        } else {
            u32::from(limit)
        };
        for sequence in 1..=last_sequence {
            let payload = if let Some(lifetime) = lifetime.as_ref() {
                loop {
                    let next = request_live(&mut **channel.borrow_mut(), cipher, lifetime)?;
                    if let Some(payload) = next {
                        break payload;
                    }
                    current()?;
                    workspace.expire(session)?;
                    session.whoami()?;
                    current()?;
                }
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
            workspace.expire(session)?;
            let admitted = budget.admit(&command, &workspace)?;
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
                } if public.is_some() => {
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
                } if let Some(worker) = &worker => {
                    #[cfg(unix)]
                    let shares_connection = |package: &Package| {
                        registry
                            .as_ref()
                            .ok_or("server_request_invalid")?
                            .shares_account_connection(package, override_package.as_ref(), &control)
                    };
                    let packages = if let Some(path) = library {
                        account::Packages::Installed(path)
                    } else {
                        #[cfg(windows)]
                        return Err("server_request_invalid");
                        #[cfg(unix)]
                        account::Packages::Registry(&shares_connection)
                    };
                    let mut account =
                        account::Account::new(session, user, current, library.map(|_| &traffic));
                    let delivered = (|| {
                        let result = if admitted {
                            workspace.handle(
                                request,
                                u64::from(sequence),
                                worker,
                                &mut account,
                                packages,
                            )?
                        } else {
                            workspace.reject_attachment(&request)
                        };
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
                                override_package.as_ref(),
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
    #[cfg(unix)]
    let key = {
        let mut tls_key = tls_key;
        Zeroizing::new(std::mem::take(&mut *tls_key).into_bytes())
    };
    let result = match (authentication, public) {
        (Authentication::Public(selection, password), Some(server)) => server.login_public_account(
            &selection,
            password,
            &control,
            |session, selected, current| {
                operation(
                    &format!("user:{}", encode_hex(&selected.user)),
                    session,
                    current,
                )
            },
            finished,
        ),
        #[cfg(unix)]
        (authentication, None) => match (authentication, registry.as_ref()) {
            (
                Authentication::Password(selection, Credential::Password(password)),
                Some(registry),
            ) => registry.login_password(
                HostPasswordLogin {
                    selection: &selection,
                    chain: chain.as_bytes(),
                    key,
                    password,
                    target: override_package.as_ref().zip(target.as_ref()).map(
                        |(package, target)| PluginAccountTarget {
                            package,
                            connection_sha256: &target.connection_sha256,
                        },
                    ),
                },
                &control,
                |session, current| operation(&user, session, current),
                finished,
            ),
            (Authentication::Device(selection), Some(registry)) => {
                let (package, instance) = package.ok_or("server_request_invalid")?;
                registry.login(
                    DeviceLogin {
                        package: &package,
                        instance: &instance,
                        selection: &selection,
                        chain: chain.as_bytes(),
                        key,
                    },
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
                    |session, current| operation(&user, session, current),
                    finished,
                )
            }
            _ => Err("server_request_invalid"),
        },
        _ => Err("server_request_invalid"),
    };
    #[cfg(windows)]
    return rotation.result(result);
    #[cfg(unix)]
    let closed = registry.map_or(Ok(()), Registry::close);
    #[cfg(unix)]
    rotation.result(match (result, closed) {
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(_)) if error.contains("unknown") => {
            Err("server_registry_unknown_cleanup_failed")
        }
        (_, Err(_)) => Err("server_registry_cleanup_failed"),
        (Ok(()), Ok(())) => Ok(()),
    })
}

fn request_live(
    channel: &mut dyn Transport,
    cipher: &LocalCipher,
    lifetime: &live::Lifetime,
) -> Result<Option<Zeroizing<Vec<u8>>>, &'static str> {
    let mut length = [0; 4];
    channel.set_deadline(lifetime.end().min(Instant::now() + live::HEARTBEAT));
    match channel.read_exact(&mut length[..1]) {
        Ok(()) => {
            lifetime.step();
            channel.set_deadline(lifetime.deadline());
            channel.read_exact(&mut length[1..]).map_err(input_error)?;
            request_body(channel, cipher, length).map(Some)
        }
        Err(error)
            if error.kind() == io::ErrorKind::TimedOut && Instant::now() < lifetime.end() =>
        {
            lifetime.step();
            channel.set_deadline(lifetime.deadline());
            Ok(None)
        }
        Err(error) => Err(input_error(error)),
    }
}
