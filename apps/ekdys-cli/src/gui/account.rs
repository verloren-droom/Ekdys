//! Runs a declarative workspace inside the owner of an authenticated account.
use super::{
    CallError, Capability, Package, Runtime, WIDGET_LIFETIME, WidgetAction, WidgetConsent, library,
    optional_string,
};
use ekdys_core::parse_json;
use ekdys_peer::account::{
    avatar,
    plugins::{CallReply, DELETED_ACCOUNT_IDS, MAX_ACCOUNT_PROJECTION_REFS, validate_call},
    presence,
    session::AccountSession,
};
use ekdys_peer::{Traffic, TrafficSample};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Instant;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Request {
    Presence {
        platform: Option<presence::Platform>,
    },
    Connection {
        request: presence::ConnectionRequest,
    },
    Separate {
        widget_id: u64,
    },
    Open {
        #[serde(default, deserialize_with = "optional_string")]
        package: Option<String>,
        sha256: String,
        #[serde(default)]
        review: bool,
    },
    Consent(WidgetConsent),
    Action(WidgetAction),
    RevokePermissions {
        sha256: String,
    },
    Close {
        widget_id: u64,
    },
}

struct Active<'a> {
    runtime: Runtime<'a>,
    lease: Option<Zeroizing<[u8; 32]>>,
    _installation: Option<library::WorkspaceLease>,
}

#[derive(Default)]
pub struct Workspace<'a> {
    active: Option<Active<'a>>,
    windows: std::collections::HashMap<u64, Active<'a>>,
    decisions: Option<(&'a dyn Decisions, String)>,
}

pub trait Decisions {
    fn get(&self, package: &[u8; 32], scope: &str)
    -> Result<Option<Vec<Capability>>, &'static str>;
    fn update(
        &self,
        package: &[u8; 32],
        scope: &str,
        capabilities: &[Capability],
    ) -> Result<(), &'static str>;
}

pub type Lease = Zeroizing<[u8; 32]>;
pub use ekdys_peer::account::plugins::OpenReply;

/// The plugin evaluator can only attach, invoke and release its exact installed package.
pub trait PluginConnection {
    fn supports_attachment_pages(&self) -> bool {
        false
    }
    fn device_presence(
        &mut self,
        platform: Option<presence::Platform>,
    ) -> Result<presence::Listing, &'static str>;
    fn device_connection(
        &mut self,
        request: &presence::ConnectionRequest,
    ) -> Result<Option<presence::Connection>, &'static str>;
    fn open_plugin(
        &mut self,
        package: &[u8; 32],
        background: bool,
    ) -> Result<OpenReply<Lease>, &'static str>;
    fn close_plugin(&mut self, package: &[u8; 32], lease: &[u8; 32]) -> Result<bool, &'static str>;
    fn call_plugin(
        &mut self,
        package: &[u8; 32],
        lease: &[u8; 32],
        value: &str,
    ) -> Result<CallReply, &'static str>;
    fn call_attachment(
        &mut self,
        package: &[u8; 32],
        lease: &[u8; 32],
        value: &str,
    ) -> Result<CallReply, &'static str> {
        self.call_plugin(package, lease, value)
    }
}

impl PluginConnection for AccountSession<'_, '_, '_> {
    fn supports_attachment_pages(&self) -> bool {
        AccountSession::supports_attachment_pages(self)
    }
    fn call_attachment(
        &mut self,
        package: &[u8; 32],
        lease: &[u8; 32],
        value: &str,
    ) -> Result<CallReply, &'static str> {
        AccountSession::call_attachment(self, package, lease, value)
    }
    fn device_presence(
        &mut self,
        platform: Option<presence::Platform>,
    ) -> Result<presence::Listing, &'static str> {
        AccountSession::device_presence(self, platform)
    }
    fn device_connection(
        &mut self,
        request: &presence::ConnectionRequest,
    ) -> Result<Option<presence::Connection>, &'static str> {
        AccountSession::device_connection(self, request)
    }
    fn open_plugin(
        &mut self,
        package: &[u8; 32],
        background: bool,
    ) -> Result<OpenReply<Lease>, &'static str> {
        AccountSession::open_plugin(self, package, background)
    }
    fn close_plugin(&mut self, package: &[u8; 32], lease: &[u8; 32]) -> Result<bool, &'static str> {
        AccountSession::close_plugin(self, package, lease)
    }
    fn call_plugin(
        &mut self,
        package: &[u8; 32],
        lease: &[u8; 32],
        value: &str,
    ) -> Result<CallReply, &'static str> {
        AccountSession::call_plugin(self, package, lease, value)
    }
}

pub struct Account<'a> {
    session: &'a mut dyn PluginConnection,
    user: &'a str,
    current: &'a dyn Fn() -> Result<(), &'static str>,
    committed: bool,
    traffic: Option<&'a Traffic>,
    sample: Option<TrafficSample>,
    plugin_denied: Option<&'static str>,
    avatar_previews: Option<Value>,
    deleted_account_ids: Option<Value>,
    attachment: bool,
}

impl<'a> Account<'a> {
    pub fn new(
        session: &'a mut dyn PluginConnection,
        user: &'a str,
        current: &'a dyn Fn() -> Result<(), &'static str>,
        traffic: Option<&'a Traffic>,
    ) -> Self {
        Self {
            session,
            user,
            current,
            committed: false,
            traffic,
            sample: None,
            plugin_denied: None,
            avatar_previews: None,
            deleted_account_ids: None,
            attachment: false,
        }
    }

    pub fn delivery(&self, result: Result<(), &'static str>) -> Result<(), &'static str> {
        if self.committed {
            result.map_err(|_| "account_workspace_unknown")
        } else {
            result
        }
    }

    fn must_close(&self, code: &str) -> bool {
        self.committed
            || matches!(
                code,
                "account_plugin_call_unknown" | "account_workspace_transport"
            )
    }
}

pub enum Outcome {
    View(Value),
    Rejected(&'static str),
}

impl Outcome {
    pub fn receipt(self, sequence: u64, workspace: &Workspace<'_>, account: &Account<'_>) -> Value {
        let mut reply = match self {
            Self::View(view) => view,
            Self::Rejected(code) => json!({"status":"rejected","code":code}),
        };
        if !account.session.supports_attachment_pages()
            && let Some(attachments) = reply
                .get_mut("view")
                .and_then(|view| view.get_mut("attachments"))
                .and_then(Value::as_object_mut)
        {
            attachments.remove("pageUpload");
        }
        reply["sequence"] = sequence.into();
        if account.traffic.is_some()
            && matches!(
                reply["status"].as_str(),
                Some("view" | "action_rejected" | "attachment_part" | "attachment_staged")
            )
        {
            if let Some(reason) = account.plugin_denied {
                reply["pluginConnection"] = json!({"reason": reason});
            } else if reply["widgetId"]
                .as_u64()
                .is_some_and(|id| workspace.connected_widget(id))
            {
                reply["pluginConnection"] = json!({"traffic": account.sample});
            }
        }
        if reply["status"] == "view"
            && let Some(ids) = &account.deleted_account_ids
            && reply.to_string().len() + ids.to_string().len() + DELETED_ACCOUNT_IDS.len() + 4
                <= crate::gui_frames::MAX_RESPONSE
        {
            reply[DELETED_ACCOUNT_IDS] = ids.clone();
        }
        if reply["status"] == "view"
            && let Some(previews) = &account.avatar_previews
            && reply.to_string().len() + previews.to_string().len() + 20
                <= crate::gui_frames::MAX_RESPONSE
        {
            reply[avatar::PREVIEWS_FIELD] = previews.clone();
        }
        reply
    }
}

pub enum Packages<'a> {
    Registry(&'a dyn Fn(&Package) -> Result<bool, &'static str>),
    Installed(&'a Path),
}

impl Packages<'_> {
    fn load(
        self,
        path: Option<&str>,
        digest: &str,
    ) -> Result<(Option<library::WorkspaceLease>, Package), &'static str> {
        match (self, path.map(Path::new)) {
            (Self::Registry(shares_connection), Some(path)) if path.is_absolute() => {
                let package = Package::read(path)?;
                package.require_sha256(digest)?;
                if !shares_connection(&package)? {
                    return Err("account_workspace_package");
                }
                Ok((None, package))
            }
            (Self::Installed(root), None) => {
                let (selection, package) = library::open_workspace(root, digest)?;
                if !package.manifest().has_server_connection()
                    || !package
                        .manifest()
                        .permissions
                        .iter()
                        .any(|permission| permission.capability == Capability::AccountInvoke)
                {
                    return Err("account_workspace_package");
                }
                Ok((Some(selection), package))
            }
            _ => Err("account_workspace_package"),
        }
    }
}

impl<'a> Workspace<'a> {
    pub fn with_decisions(store: &'a dyn Decisions, deployment: &str, user: &str) -> Self {
        let mut scope = ring::digest::Context::new(&ring::digest::SHA256);
        scope.update(b"Ekdys plugin approval account\0\x01");
        scope.update(deployment.as_bytes());
        scope.update(user.as_bytes());
        Self {
            active: None,
            windows: Default::default(),
            decisions: Some((
                store,
                ekdys_core::encoding::encode_hex(scope.finish().as_ref()),
            )),
        }
    }

    fn connected_widget(&self, id: u64) -> bool {
        self.windows
            .get(&id)
            .or_else(|| self.active.as_ref().filter(|a| a.runtime.id == id))
            .is_some_and(|a| a.lease.is_some())
    }

    pub fn is_attachment_request(&self, request: &Request) -> bool {
        let Request::Action(WidgetAction {
            widget_id,
            revision,
            action,
            ..
        }) = request
        else {
            return false;
        };
        self.windows
            .get(widget_id)
            .or_else(|| self.active.as_ref().filter(|a| a.runtime.id == *widget_id))
            .is_some_and(|active| {
                let runtime = &active.runtime;
                runtime.widget.as_ref().is_some_and(|widget| {
                    widget.revision() == *revision
                        && widget
                            .snapshot(&runtime.host)
                            .is_ok_and(|snapshot| snapshot.view().attachment_action(action))
                })
            })
    }

    pub fn reject_attachment(&self, request: &Request) -> Outcome {
        match request {
            Request::Action(WidgetAction {
                widget_id,
                revision,
                ..
            }) => Outcome::View(json!({
                "status":"action_rejected", "widgetId":widget_id, "revision":revision,
                "code":"widget_action_declined",
            })),
            _ => Outcome::Rejected("gui_widget_stale"),
        }
    }

    pub fn handle(
        &mut self,
        request: Request,
        generation: u64,
        account: &mut Account<'_>,
        plugins: Option<(&'a Path, Packages<'_>)>,
    ) -> Result<Outcome, &'static str> {
        (account.current)()?;
        let target = match &request {
            Request::Action(WidgetAction { widget_id, .. })
            | Request::Close { widget_id }
            | Request::Consent(WidgetConsent { widget_id, .. }) => Some(*widget_id),
            Request::Open {
                package: None,
                sha256,
                review: true,
            }
            | Request::RevokePermissions { sha256 } => self
                .windows
                .iter()
                .find(|(_, w)| {
                    ekdys_core::encoding::encode_hex(w.runtime.package.sha256()) == *sha256
                })
                .map(|(id, _)| *id),
            _ => None,
        };
        if let Some(id) = target
            && let Some(window) = self.windows.remove(&id)
        {
            let main = self.active.replace(window);
            let result = self.handle(request, generation, account, plugins);
            if let Some(window) = self.active.take() {
                self.windows.insert(window.runtime.id, window);
            }
            self.active = main;
            return result;
        }
        account.attachment = self.is_attachment_request(&request);
        let result: Result<Value, CallError> = match request {
            Request::Separate { widget_id } => (|| {
                if !self.windows.contains_key(&widget_id) {
                    let active = self.selected(widget_id)?;
                    if !active.runtime.installed {
                        return Err("gui_widget_stale".into());
                    }
                    active.runtime.current()?;
                    self.windows
                        .insert(widget_id, self.active.take().expect("checked active"));
                }
                Ok(json!({"status":"separated","widgetId":widget_id}))
            })(),
            Request::Presence { platform } => {
                let listing = match account.session.device_presence(platform) {
                    Err("account_presence_unavailable") => {
                        return Ok(Outcome::Rejected("account_presence_unavailable"));
                    }
                    result => result?,
                };
                (account.current)()?;
                return Ok(Outcome::View(
                    json!({"status":"presence","listing":listing}),
                ));
            }
            Request::Connection { request } => {
                if let Err(code) = request.validate() {
                    return Ok(Outcome::Rejected(code));
                }
                let connection = match account.session.device_connection(&request) {
                    Err(code @ "account_device_connection_unavailable") => {
                        return Ok(Outcome::Rejected(code));
                    }
                    result => result?,
                };
                (account.current)()?;
                return Ok(Outcome::View(
                    json!({"status":"device_connection","connection":connection}),
                ));
            }
            Request::Open {
                package,
                sha256,
                review,
            } => (|| {
                let (worker, packages) = plugins.ok_or("account_workspace_unavailable")?;
                let loaded = packages.load(package.as_deref(), &sha256);
                let session_grants = if review {
                    loaded.as_ref().ok().and_then(|(_, package)| {
                        let runtime = &self.active.as_ref()?.runtime;
                        (runtime.installed
                            && !runtime.remembered
                            && runtime.widget.is_some()
                            && runtime.current().is_ok()
                            && runtime.package.sha256() == package.sha256())
                        .then(|| runtime.selected.clone())
                    })
                } else {
                    None
                };
                let (installation, package) = loaded?;
                let installed = installation.is_some();
                if self
                    .windows
                    .values()
                    .any(|w| w.runtime.package.manifest().id == package.manifest().id)
                {
                    return Err("gui_widget_stale".into());
                }
                self.close_current(account.session)
                    .map_err(|_| "account_workspace_transport")?;
                let mut runtime = Runtime::new(package, worker, generation, installed)?;
                let mut response = runtime.description();
                let mut lease = None;
                if installed && let Some((store, scope)) = &self.decisions {
                    response["canRemember"] = true.into();
                    let saved = store.get(runtime.package.sha256(), scope)?;
                    if let Some(selected) = saved {
                        if review {
                            response["granted"] = json!(selected);
                            response["remembered"] = true.into();
                        } else {
                            runtime.grant(&selected, Instant::now() + WIDGET_LIFETIME)?;
                            runtime.remembered = true;
                            response = match runtime.mount_with(|runtime, input| {
                                evaluate(
                                    runtime,
                                    input,
                                    account,
                                    &mut lease,
                                    self.decisions.as_ref(),
                                )
                            }) {
                                Ok(view) => view,
                                Err(error) => {
                                    if let Some(lease) = lease {
                                        account
                                            .session
                                            .close_plugin(runtime.package.sha256(), &lease)
                                            .map_err(|_| "account_workspace_transport")?;
                                    }
                                    return Err(error);
                                }
                            };
                            response["remembered"] = true.into();
                            response["plugin"] = runtime.package.manifest().id.as_str().into();
                            response["lifetimeSeconds"] = WIDGET_LIFETIME.as_secs().into();
                            response["granted"] = json!(selected);
                        }
                    }
                }
                if review && response.get("granted").is_none() {
                    response["granted"] = json!(session_grants.unwrap_or_default());
                }
                self.active = Some(Active {
                    runtime,
                    lease,
                    _installation: installation,
                });
                Ok(response)
            })(),
            Request::Consent(WidgetConsent {
                widget_id,
                selected,
                remember,
            }) => (|| {
                let active = self.selected(widget_id)?;
                if active.runtime.widget.is_some() {
                    return Err("gui_consent_already_resolved".into());
                }
                active.runtime.current()?;
                let Some(selected) = selected else {
                    self.active = None;
                    return Ok(json!({"status":"declined", "widgetId":widget_id}));
                };
                let mut active = self.active.take().ok_or("gui_widget_unavailable")?;
                let result = (|| {
                    active
                        .runtime
                        .grant(&selected, Instant::now() + WIDGET_LIFETIME)?;
                    if remember
                        && (selected.is_empty()
                            || !active.runtime.installed
                            || self.decisions.is_none())
                    {
                        return Err("gui_permission_state_unavailable".into());
                    }
                    if active.runtime.installed
                        && let Some((store, scope)) = &self.decisions
                    {
                        store.update(
                            active.runtime.package.sha256(),
                            scope,
                            if remember { &selected } else { &[] },
                        )?;
                        active.runtime.remembered = remember;
                    }
                    let Active { runtime, lease, .. } = &mut active;
                    runtime.mount_with(|runtime, input| {
                        evaluate(runtime, input, account, lease, self.decisions.as_ref())
                    })
                })();
                self.active = Some(active);
                if result
                    .as_ref()
                    .is_err_and(|error| !account.must_close(error.code()))
                {
                    self.close_current(account.session)
                        .map_err(|_| "account_workspace_transport")?;
                }
                result
            })(),
            Request::Action(WidgetAction {
                widget_id,
                revision,
                action,
                value,
                quote,
                device,
            }) => (|| {
                self.check_remembered()?;
                let Active { runtime, lease, .. } = self
                    .active
                    .as_mut()
                    .filter(|active| active.runtime.id == widget_id)
                    .ok_or("gui_widget_stale")?;
                runtime.action_with(revision, &action, value, quote, device, |runtime, input| {
                    evaluate(runtime, input, account, lease, self.decisions.as_ref())
                })
            })(),
            Request::RevokePermissions { sha256 } => (|| {
                let (_, packages) = plugins.ok_or("account_workspace_unavailable")?;
                let (_installation, package) = packages.load(None, &sha256)?;
                if self
                    .active
                    .as_ref()
                    .is_some_and(|active| active.runtime.package.sha256() == package.sha256())
                {
                    self.close_current(account.session)
                        .map_err(|_| "account_workspace_transport")?;
                }
                if let Some((store, scope)) = &self.decisions {
                    store.update(package.sha256(), scope, &[])?;
                }
                Ok(json!({"status":"permissions_revoked"}))
            })(),
            Request::Close { widget_id } => {
                if self
                    .active
                    .as_ref()
                    .is_none_or(|active| active.runtime.id != widget_id)
                {
                    return Ok(Outcome::Rejected("gui_widget_stale"));
                }
                self.close_current(account.session)?;
                Ok(json!({"status":"closed", "widgetId":widget_id}))
            }
        };
        if result.is_ok()
            && let Err(error) = self.check_remembered()
        {
            self.close_current(account.session)?;
            return if account.committed {
                Err("account_workspace_unknown")
            } else {
                Ok(Outcome::Rejected(error))
            };
        }
        (account.current)()?;
        if account.committed
            && result
                .as_ref()
                .is_ok_and(|reply| reply["status"] == "action_rejected")
        {
            return Err("account_workspace_unknown");
        }
        match result {
            Ok(view) => Ok(Outcome::View(view)),
            Err(error) if account.must_close(error.code()) => Err(error.code()),
            Err(error) => {
                self.expire_current(account.session)?;
                Ok(Outcome::Rejected(error.code()))
            }
        }
    }

    fn selected(&mut self, generation: u64) -> Result<&mut Active<'a>, &'static str> {
        self.active
            .as_mut()
            .filter(|active| active.runtime.id == generation)
            .ok_or("gui_widget_stale")
    }

    fn check_remembered(&mut self) -> Result<(), &'static str> {
        if let Some(active) = &mut self.active {
            Self::refresh_remembered(active, self.decisions.as_ref())?;
        }
        Ok(())
    }

    fn refresh_remembered(
        active: &mut Active<'a>,
        decisions: Option<&(&'a dyn Decisions, String)>,
    ) -> Result<(), &'static str> {
        if active.runtime.remembered {
            let (store, scope) = decisions.ok_or("gui_permission_state_unavailable")?;
            let runtime = &mut active.runtime;
            let selected = store
                .get(runtime.package.sha256(), scope)?
                .ok_or("gui_permission_state_changed")?;
            if selected != runtime.selected {
                return Err("gui_permission_state_changed");
            }
            if runtime.deadline <= Instant::now() + std::time::Duration::from_secs(5) {
                runtime
                    .grant(&selected, Instant::now() + WIDGET_LIFETIME)
                    .map_err(|e| e.code())?;
                runtime
                    .widget
                    .as_mut()
                    .ok_or("gui_widget_unavailable")?
                    .renew_authorization(&runtime.host)
                    .map_err(|e| e.code())?;
            }
        }
        Ok(())
    }

    pub fn expire(&mut self, session: &mut dyn PluginConnection) -> Result<(), &'static str> {
        self.expire_current(session)?;
        let mut result = Ok(());
        self.windows.retain(|_, active| {
            if Self::refresh_remembered(active, self.decisions.as_ref()).is_ok()
                && active.runtime.current().is_ok()
            {
                return true;
            }
            if let Some(lease) = active.lease.take() {
                result = session
                    .close_plugin(active.runtime.package.sha256(), &lease)
                    .map(|_| ())
                    .and(result);
            }
            false
        });
        result
    }

    fn expire_current(&mut self, session: &mut dyn PluginConnection) -> Result<(), &'static str> {
        if self.check_remembered().is_err()
            || self
                .active
                .as_ref()
                .is_some_and(|active| active.runtime.current().is_err())
        {
            self.close_current(session)?;
        }
        Ok(())
    }

    pub fn close(&mut self, session: &mut dyn PluginConnection) -> Result<(), &'static str> {
        let mut result = self.close_current(session);
        for (_, active) in self.windows.drain() {
            if let Some(lease) = active.lease {
                result = session
                    .close_plugin(active.runtime.package.sha256(), &lease)
                    .map(|_| ())
                    .and(result);
            }
        }
        result
    }
    fn close_current(&mut self, session: &mut dyn PluginConnection) -> Result<(), &'static str> {
        if let Some(active) = self.active.take()
            && let Some(lease) = active.lease
        {
            session.close_plugin(active.runtime.package.sha256(), &lease)?;
        }
        Ok(())
    }
}

fn evaluate(
    runtime: &Runtime<'_>,
    input: &str,
    account: &mut Account<'_>,
    lease: &mut Option<Zeroizing<[u8; 32]>>,
    decisions: Option<&(&dyn Decisions, String)>,
) -> Result<String, CallError> {
    let plugin = &runtime.package.manifest().id;
    let Ok(ticket) = runtime.host.begin_call(plugin, Capability::AccountInvoke) else {
        return runtime.evaluate(input);
    };
    let check = || -> Result<(), CallError> {
        (account.current)()?;
        runtime.current()?;
        if runtime.remembered {
            let (store, scope) = decisions.ok_or("gui_permission_state_unavailable")?;
            if store.get(runtime.package.sha256(), scope)?.as_deref() != Some(&runtime.selected) {
                return Err("gui_permission_state_changed".into());
            }
        }
        runtime
            .host
            .validate_call(plugin, &ticket, Capability::AccountInvoke)
            .map_err(|error| error.code())?;
        Ok(())
    };
    check()?;
    let mut body = parse_json(input).map_err(|_| "account_workspace_input")?;
    let mut request_id = [0; 16];
    SystemRandom::new()
        .fill(&mut request_id)
        .map_err(|_| "account_workspace_random")?;
    body["account"] =
        json!({"id":account.user, "requestId":ekdys_core::encoding::encode_hex(&request_id)});
    if account.attachment {
        body["account"]["matchStagingReceipt"] = true.into();
        body["account"]["readAttachmentPart"] = true.into();
    }
    let output = runtime.evaluate(&Zeroizing::new(body.to_string()))?;
    let result = parse_json(&output).map_err(|_| "account_workspace_output")?;
    let Some(intent) = result.get("accountRequest") else {
        check()?;
        return Ok(output);
    };
    let expected = result
        .get("stagingReceipt")
        .map(|receipt| {
            receipt
                .as_str()
                .filter(|text| account.attachment && (1..=256).contains(&text.len()))
                .ok_or("account_workspace_request")
        })
        .transpose()?;
    let read_part = result
        .get("readPart")
        .map(|part| {
            part.as_u64()
                .filter(|_| account.attachment && expected.is_none())
                .ok_or("account_workspace_request")
        })
        .transpose()?;
    let value = intent
        .as_str()
        .filter(|value| {
            result.as_object().is_some_and(|fields| {
                fields.len() == 1 + usize::from(expected.is_some() || read_part.is_some())
            }) && (if account.attachment {
                ekdys_peer::account::plugins::validate_attachment_call(value)
            } else {
                validate_call(value)
            })
            .is_ok()
                && !value.starts_with(ekdys_core::PLUGIN_API_REQUEST_PREFIX)
        })
        .ok_or("account_workspace_request")?;
    check()?;
    let digest = runtime.package.sha256();
    if lease.is_none() {
        match account
            .session
            .open_plugin(digest, false)
            .map_err(|_| "account_workspace_transport")?
        {
            OpenReply::Opened(id) => *lease = Some(id),
            OpenReply::PackageNotSelected => account.plugin_denied = Some("package_not_selected"),
            OpenReply::ServiceUnavailable => account.plugin_denied = Some("service_unavailable"),
            OpenReply::Denied => {}
        }
    }
    check()?;
    let mut reply = if let Some(id) = lease.as_ref() {
        if let Some(traffic) = account.traffic {
            traffic.restart();
        }
        let reply = if account.attachment {
            account.session.call_attachment(digest, id, value)
        } else {
            account.session.call_plugin(digest, id, value)
        }
        .map_err(|code| {
            if code == "account_plugin_call_unknown" {
                code
            } else {
                "account_workspace_transport"
            }
        })?;
        account.sample = account.traffic.map(Traffic::take_sample);
        reply
    } else {
        CallReply::Denied
    };
    account.committed = matches!(reply, CallReply::Committed(_) | CallReply::Unknown);
    check()?;
    // Only the authenticated response can acknowledge this particular fragment.
    // All other results still go through the plugin, including size-policy changes.
    if let CallReply::Read(actual) | CallReply::Committed(actual) = &reply
        && expected == Some(actual.as_str())
    {
        return Ok(r#"{"attachmentStaged":true}"#.into());
    }
    // The widget owner still checks the action, expected decoded length,
    // canonical encoding and current grant before releasing this read.
    if let (Some(part), CallReply::Read(actual)) = (read_part, &reply)
        && let Ok(value) = parse_json(actual)
        && value.as_object().is_some_and(|fields| fields.len() == 2)
        && value["part"].as_u64() == Some(part)
        && let Some(data) = value["data"].as_str()
    {
        return Ok(json!({"attachmentPart": data}).to_string());
    }
    if let CallReply::Read(value) | CallReply::Committed(value) = &mut reply
        && (value.contains(avatar::PREVIEWS_FIELD) || value.contains(DELETED_ACCOUNT_IDS))
        && let Ok(mut object) = parse_json(value)
        && let Some(fields) = object.as_object_mut()
    {
        if let Some(ids) = fields.get(DELETED_ACCOUNT_IDS)
            && ids.as_array().is_some_and(|ids| {
                !ids.is_empty()
                    && ids.len() <= MAX_ACCOUNT_PROJECTION_REFS
                    && ids.iter().all(|id| {
                        id.as_str()
                            .and_then(ekdys_core::encoding::parse_user_id)
                            .is_some()
                    })
            })
        {
            account.deleted_account_ids = Some(ids.clone());
        }
        if let Some(previews) = fields.remove(avatar::PREVIEWS_FIELD) {
            if let Some(fields) = previews.as_object()
                && !fields.is_empty()
                && fields.len() <= avatar::MAX_PREVIEWS
                && fields.iter().all(|(id, preview)| {
                    ekdys_core::encoding::parse_user_id(id).is_some()
                        && preview.as_str().is_some_and(|encoded| {
                            encoded.len() == data_encoding::BASE64.encode_len(avatar::PREVIEW_BYTES)
                                && data_encoding::BASE64
                                    .decode(encoded.as_bytes())
                                    .is_ok_and(|bytes| bytes.len() == avatar::PREVIEW_BYTES)
                        })
                })
            {
                account.avatar_previews = Some(previews);
            }
            *value = Zeroizing::new(object.to_string());
        }
    }
    body["accountResult"] = match &reply {
        CallReply::Read(value) => json!({"status":"read","value":value.as_str()}),
        CallReply::Committed(value) => json!({"status":"committed","value":value.as_str()}),
        CallReply::Denied => json!({"status":"denied"}),
        CallReply::Rejected => json!({"status":"rejected"}),
        CallReply::Unknown => return Err("account_workspace_unknown".into()),
    };
    if matches!(reply, CallReply::Denied) && account.plugin_denied.is_none() {
        account.plugin_denied = Some("denied");
    }
    if let CallReply::Denied = reply
        && let Some(id) = lease.take()
    {
        account
            .session
            .close_plugin(digest, &id)
            .map_err(|_| "account_workspace_transport")?;
    }
    let output = runtime.evaluate(&Zeroizing::new(body.to_string()))?;
    check()?;
    Ok(output)
}

#[cfg(test)]
mod device_tests;
