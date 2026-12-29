//! Runs a declarative workspace inside the owner of an authenticated account.
use super::{
    CallError, Capability, MediaRead, Package, Runtime, WIDGET_LIFETIME, WidgetAction,
    WidgetConsent, library, optional_string,
};
use ekdys_peer::account::{
    avatar, live,
    plugins::{CallReply, DELETED_ACCOUNT_IDS},
    presence,
    session::AccountSession,
};
use ekdys_peer::{Traffic, TrafficSample};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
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
    ReleaseForeground {},
    Open {
        #[serde(default, deserialize_with = "optional_string")]
        package: Option<String>,
        sha256: String,
        #[serde(default)]
        review: bool,
    },
    Consent(WidgetConsent),
    Action(WidgetAction),
    MediaRead(MediaRead),
    RevokePermissions {
        sha256: String,
    },
    Close {
        widget_id: u64,
    },
}

struct PluginLease {
    id: Lease,
    background: bool,
}

struct Active<'a> {
    runtime: Runtime<'a>,
    lease: Option<PluginLease>,
    _installation: Option<library::WorkspaceLease>,
}

#[derive(Default)]
pub struct Workspace<'a> {
    active: Option<Active<'a>>,
    windows: HashMap<u64, Active<'a>>,
    decisions: Option<(&'a dyn Decisions, String)>,
    next_maintenance: Option<Instant>,
}

pub type Selections = HashMap<[u8; 32], Vec<Capability>>;

pub trait Decisions {
    fn for_account(&self, scope: &str) -> Result<Selections, &'static str>;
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
        attachment: bool,
    ) -> Result<CallReply, &'static str>;
}

impl PluginConnection for AccountSession<'_, '_, '_> {
    fn supports_attachment_pages(&self) -> bool {
        true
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
        attachment: bool,
    ) -> Result<CallReply, &'static str> {
        if attachment {
            self.call_attachment(package, lease, value)
        } else {
            AccountSession::call_plugin(self, package, lease, value)
        }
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
        attachment: bool,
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
            attachment,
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
            attachments.remove("pageTransfer");
        }
        reply["sequence"] = sequence.into();
        if matches!(
            reply["status"].as_str(),
            Some("view" | "action_rejected" | "attachment_part" | "attachment_staged")
        ) {
            if let Some(reason) = account.plugin_denied {
                reply["pluginConnection"] = json!({"reason": reason});
            } else if let Some(lease) = reply["widgetId"]
                .as_u64()
                .and_then(|id| workspace.lease(id))
            {
                reply["pluginConnection"] =
                    json!({"traffic": account.sample, "background":lease.background});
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
            decisions: Some((
                store,
                ekdys_core::encoding::encode_hex(scope.finish().as_ref()),
            )),
            ..Self::default()
        }
    }

    fn find(&self, id: u64) -> Option<&Active<'a>> {
        self.windows
            .get(&id)
            .or_else(|| self.active.as_ref().filter(|a| a.runtime.id == id))
    }

    fn lease(&self, id: u64) -> Option<&PluginLease> {
        self.find(id)?.lease.as_ref()
    }

    /// Only the currently authorized view can opt into attachment-sized frames.
    pub(crate) fn is_attachment(&self, request: &Request) -> bool {
        let Request::Action(action) = request else {
            return false;
        };
        let Some(active) = self.find(action.widget_id) else {
            return false;
        };
        let runtime = &active.runtime;
        runtime
            .widget
            .as_ref()
            .filter(|widget| widget.revision() == action.revision)
            .and_then(|widget| widget.snapshot(&runtime.host).ok())
            .is_some_and(|snapshot| snapshot.view().attachment_action(&action.action))
            && runtime.check_account(self.decisions.as_ref()).is_ok()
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
            | Request::MediaRead(MediaRead { widget_id, .. })
            | Request::Separate { widget_id }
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
        let separate = matches!(request, Request::Separate { .. });
        let opened = matches!(request, Request::Open { .. } | Request::Consent(_));
        let uses_widget = matches!(request, Request::Action(_) | Request::MediaRead(_));
        if uses_widget {
            if self
                .active
                .as_ref()
                .is_none_or(|active| Some(active.runtime.id) != target)
            {
                return Ok(Outcome::Rejected("gui_widget_stale"));
            }
            if let Err(error) = self.check_current() {
                self.close_current(account.session)?;
                return Ok(Outcome::Rejected(error));
            }
        }
        let delivers_widget = separate || opened || uses_widget;
        let result: Result<Value, CallError> = match request {
            Request::Separate { widget_id } => (|| {
                if !self.selected(widget_id)?.runtime.installed {
                    return Err("gui_widget_stale".into());
                }
                Ok(json!({"status":"separated","widgetId":widget_id}))
            })(),
            Request::ReleaseForeground {} => {
                for active in self.active.iter_mut().chain(self.windows.values_mut()) {
                    if active.lease.as_ref().is_some_and(|lease| !lease.background) {
                        active.release(account.session)?;
                    }
                }
                Ok(json!({"status":"foreground_released"}))
            }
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
                    .any(|w| w.runtime.package.manifest().name == package.manifest().name)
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
                                            .close_plugin(runtime.package.sha256(), &lease.id)
                                            .map_err(|_| "account_workspace_transport")?;
                                    }
                                    return Err(error);
                                }
                            };
                            response["remembered"] = true.into();
                            response["plugin"] = runtime.package.manifest().name.as_str().into();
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
            Request::Action(action) => self.active.as_mut().expect("checked widget").action(
                action,
                account,
                self.decisions.as_ref(),
            ),
            Request::MediaRead(read) => self
                .active
                .as_mut()
                .expect("checked widget")
                .runtime
                .read_media(read),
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
        if delivers_widget
            && result.is_ok()
            && let Err(error) = self.check_current()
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
            Ok(view) => {
                if separate {
                    let active = self.active.take().expect("checked separation target");
                    self.windows.insert(active.runtime.id, active);
                } else if opened && let Some(active) = &self.active {
                    active.schedule(&mut self.next_maintenance, Instant::now() + live::HEARTBEAT);
                }
                Ok(Outcome::View(view))
            }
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

    fn check_current(&self) -> Result<(), &'static str> {
        if let Some(active) = &self.active {
            active.runtime.check_account(self.decisions.as_ref())?;
        }
        Ok(())
    }

    pub(crate) fn wake_at(&self, heartbeat: Instant) -> Instant {
        if self.active.is_none() && self.windows.is_empty() {
            return heartbeat;
        }
        self.next_maintenance
            .map_or(heartbeat, |at| at.min(heartbeat))
    }

    pub fn expire(&mut self, session: &mut dyn PluginConnection) -> Result<(), &'static str> {
        let now = Instant::now();
        if self.next_maintenance.is_some_and(|at| now < at) {
            return Ok(());
        }
        self.sweep(session, now)
    }

    pub(crate) fn sweep(
        &mut self,
        session: &mut dyn PluginConnection,
        now: Instant,
    ) -> Result<(), &'static str> {
        self.next_maintenance = None;
        if self.active.is_none() && self.windows.is_empty() {
            return Ok(());
        }
        // Incoming commands must never postpone a pending expiry or account
        // review. Only this sweep replaces the earliest scheduled deadline.
        let heartbeat = now + live::HEARTBEAT;
        // Every workspace belongs to this account and one exact package.
        // Read the protected record once for this sweep, never across operations.
        let mut selections = None;
        let mut retain = |active: &Active<'_>| {
            if active.runtime.deadline <= now {
                return false;
            }
            let grant = active.runtime.check_grant(|digest| {
                let current = selections.get_or_insert_with(|| {
                    self.decisions
                        .as_ref()
                        .and_then(|(store, scope)| store.for_account(scope).ok())
                        .unwrap_or_default()
                });
                Ok(current.remove(digest))
            });
            if grant.is_err() {
                return false;
            }
            active.schedule(&mut self.next_maintenance, heartbeat);
            true
        };
        let expired = self.active.as_ref().is_some_and(|active| !retain(active));
        let mut result = Ok(());
        self.windows.retain(|_, active| {
            if retain(active) {
                return true;
            }
            result = active.release(session).and(result);
            false
        });
        if expired {
            result = self.close_current(session).and(result);
        }
        result
    }

    fn expire_current(&mut self, session: &mut dyn PluginConnection) -> Result<(), &'static str> {
        if self.check_current().is_err() {
            self.close_current(session)?;
        }
        Ok(())
    }

    pub fn close(&mut self, session: &mut dyn PluginConnection) -> Result<(), &'static str> {
        self.next_maintenance = None;
        let mut result = self.close_current(session);
        for (_, mut active) in self.windows.drain() {
            result = active.release(session).and(result);
        }
        result
    }
    fn close_current(&mut self, session: &mut dyn PluginConnection) -> Result<(), &'static str> {
        if let Some(mut active) = self.active.take() {
            active.release(session)?;
        }
        Ok(())
    }
}

impl Runtime<'_> {
    fn check_account(
        &self,
        decisions: Option<&(&dyn Decisions, String)>,
    ) -> Result<(), &'static str> {
        self.check_grant(|digest| {
            let (store, scope) = decisions.ok_or("gui_permission_state_unavailable")?;
            store.get(digest, scope)
        })
        .map(|_| ())
    }
}

impl Active<'_> {
    fn release(&mut self, session: &mut dyn PluginConnection) -> Result<(), &'static str> {
        if let Some(lease) = self.lease.take() {
            session.close_plugin(self.runtime.package.sha256(), &lease.id)?;
        }
        Ok(())
    }

    fn schedule(&self, next: &mut Option<Instant>, heartbeat: Instant) {
        // The account always ends before a mounted widget's grant.
        // Only consent expiry and revocation checks can require earlier work.
        let mut at = self.runtime.deadline;
        if self.runtime.remembered {
            at = at.min(heartbeat);
        }
        *next = Some(next.map_or(at, |previous| previous.min(at)));
    }

    fn action(
        &mut self,
        request: WidgetAction,
        account: &mut Account<'_>,
        decisions: Option<&(&dyn Decisions, String)>,
    ) -> Result<Value, CallError> {
        let Self { runtime, lease, .. } = self;
        let permit = if request.background {
            if !lease.as_ref().is_some_and(|lease| lease.background)
                || request.value.is_some()
                || request.quote.is_some()
                || !runtime.widget.as_ref().is_some_and(|widget| {
                    request.revision == widget.revision()
                        && widget.snapshot(&runtime.host).is_ok_and(|snapshot| {
                            snapshot.view().background_action(&request.action)
                        })
                })
            {
                return Err("gui_background_denied".into());
            }
            Some(
                runtime
                    .host
                    .begin_call(&runtime.package.manifest().name, Capability::BackgroundRun)
                    .map_err(|_| "gui_background_denied")?,
            )
        } else {
            None
        };
        let response = runtime.action_with(request, |runtime, input| {
            evaluate(runtime, input, account, lease, decisions)
        })?;
        if let Some(permit) = permit {
            runtime
                .host
                .finish_call(
                    &runtime.package.manifest().name,
                    permit,
                    Capability::BackgroundRun,
                )
                .map_err(|_| "gui_background_denied")?;
        }
        Ok(response)
    }
}

mod evaluation;
use evaluation::evaluate;

#[cfg(test)]
mod device_tests;
#[cfg(test)]
mod maintenance_tests;
