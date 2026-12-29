//! One GUI-owned application connection; Host owns each admitted widget.
pub mod account;
#[cfg(unix)]
mod approvals;
#[cfg(unix)]
pub use approvals::SharedDecisions;
mod device;
mod media;
use media::MediaRead;
mod preview;
use crate::plugin_library as library;
pub use preview::run_preview;
pub mod request;
mod updates;

use crate::{
    gui_channel::Channel,
    gui_frames,
    host::{
        CallError, execute_authorized,
        widget::{QuoteSelection, WidgetSession, optional_string, present_object, supports_widget},
    },
    packages,
};
use ekdys_core::{Capability, Consent, Host, MAX_MANIFEST_BYTES, Manifest};
use ekdys_executor::{Cancellation, ExecutionReport, WorkerCommand};
use ekdys_package::{HashedPayload, MAX_EXACT_BYTES, MAX_SOURCE_BYTES, Package, source::Origin};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const SELECTION_LIFETIME: Duration = Duration::from_secs(300);
const CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(60);
const WIDGET_LIFETIME: Duration = Duration::from_secs(30 * 60);
const RENEW_BEFORE: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_SEQUENCE: u64 = ekdys_core::MAX_SAFE_INTEGER;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WidgetConsent {
    widget_id: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    selected: Option<Vec<Capability>>,
    #[serde(default)]
    remember: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WidgetAction {
    widget_id: u64,
    #[serde(default)]
    background: bool,
    revision: u64,
    action: String,
    #[serde(default, deserialize_with = "optional_string")]
    value: Option<String>,
    #[serde(default, deserialize_with = "present_object")]
    quote: Option<QuoteSelection>,
    #[serde(default, deserialize_with = "present_object")]
    device: Option<device::Reply>,
}

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Operation {
    Preview {
        manifest_bytes: usize,
        source_bytes: usize,
        resource_bytes: usize,
        locale: String,
    },
    PreviewReset {
        widget_id: u64,
        locale: String,
    },
    PreviewCommand {
        widget_id: u64,
        command: String,
    },
    Open {
        directory: String,
    },
    OpenSelected {
        #[serde(rename = "manifestBytes")]
        manifest_bytes: usize,
        #[serde(rename = "sourceBytes")]
        source_bytes: usize,
        #[serde(rename = "resourceBytes", default)]
        resource_bytes: usize,
    },
    PluginList {
        #[serde(default, deserialize_with = "present_object")]
        cursor: Option<library::ListCursor>,
    },
    PluginLogo {
        sha256: String,
    },
    PluginAbout {
        sha256: String,
    },
    PluginStorage {
        sha256: String,
    },
    PluginClearStorage {
        sha256: String,
        kind: library::StorageKind,
    },
    PluginSelectLocal {
        path: String,
        archive: bool,
        sha256: Option<String>,
    },
    PluginSelectFiles {
        sha256: Option<String>,
        manifest_bytes: usize,
        source_bytes: usize,
        #[serde(default)]
        resource_bytes: usize,
    },
    PluginSelectArchive {
        archive_bytes: usize,
        sha256: Option<String>,
    },
    PluginInstallSelection {
        selection: u64,
        sha256: Option<String>,
    },
    PluginDiscardSelection {
        selection: u64,
    },
    PluginInstallNetwork {
        url: String,
        sha256: Option<String>,
    },
    ServerPluginCheckUpdate {
        name: String,
        sha256: String,
        repository: String,
        version: String,
    },
    PluginCheckUpdate {
        sha256: String,
    },
    PluginUpdate {
        sha256: String,
        candidate: String,
    },
    ServerProfile {
        bytes: usize,
        #[serde(rename = "expectedOrigin")]
        expected_origin: Option<String>,
        #[serde(default, rename = "discoverServices")]
        discover_services: bool,
    },
    Separate {
        widget_id: u64,
    },
    PluginEnable {
        sha256: String,
        #[serde(default)]
        review: bool,
    },
    PluginUninstall {
        sha256: String,
    },
    PluginRevoke {
        sha256: String,
    },
    Consent(WidgetConsent),
    Action(WidgetAction),
    MediaRead(MediaRead),
    MediaInspect(media::MediaInspect),
    Revoke {
        widget_id: u64,
    },
    Close {
        widget_id: u64,
    },
    Shutdown {},
}

fn request(text: &str, session: &str, sequence: u64) -> Result<(Operation, bool), &'static str> {
    let (operation, progress) = gui_frames::decode_request(text, session, sequence)?;
    if text.len() > gui_frames::MAX_REQUEST
        && !matches!(
            operation,
            Operation::Action(WidgetAction {
                device: Some(_),
                ..
            })
        )
    {
        return Err("gui_frame_too_large");
    }
    if progress
        && !matches!(
            operation,
            Operation::PluginCheckUpdate { .. }
                | Operation::ServerPluginCheckUpdate { .. }
                | Operation::PluginUpdate { .. }
                | Operation::PluginInstallNetwork { .. }
                | Operation::PluginInstallSelection { .. }
                | Operation::PluginEnable { .. }
        )
    {
        return Err("gui_request_invalid");
    }
    Ok((operation, progress))
}

struct Runtime<'a> {
    host: Host,
    package: Arc<Package>,
    worker: &'a Path,
    id: u64,
    deadline: Instant,
    widget: Option<WidgetSession>,
    media: Option<(u64, crate::host::media::MediaInfo)>,
    installed: bool,
    remembered: bool,
    selected: Vec<Capability>,
    pending_device: Option<device::Pending>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMode {
    Direct,
    Installed,
    Review,
}

fn validate_selection(manifest: &Manifest, selected: &[Capability]) -> Result<(), &'static str> {
    if selected.len() > manifest.permissions.len()
        || selected.iter().enumerate().any(|(index, capability)| {
            selected[..index].contains(capability)
                || !manifest
                    .permissions
                    .iter()
                    .any(|permission| permission.capability == *capability)
        })
    {
        return Err("gui_consent_selection_invalid");
    }
    if manifest
        .permissions
        .iter()
        .any(|permission| permission.required && !selected.contains(&permission.capability))
    {
        return Err("gui_required_permission_missing");
    }
    Ok(())
}

impl<'a> Runtime<'a> {
    fn new(
        package: impl Into<Arc<Package>>,
        worker: &'a Path,
        id: u64,
        installed: bool,
    ) -> Result<Self, CallError> {
        let package = package.into();
        let manifest = package.manifest();
        if !supports_widget(manifest) {
            return Err("gui_widget_capabilities_unsupported".into());
        }
        let mut host = Host::new().map_err(|e| e.code())?;
        host.install_widget(manifest.clone())
            .map_err(|e| e.code())?;
        Ok(Self {
            host,
            package,
            worker,
            id,
            deadline: Instant::now() + CONFIRMATION_TIMEOUT,
            widget: None,
            media: None,
            installed,
            remembered: false,
            selected: Vec::new(),
            pending_device: None,
        })
    }

    fn description(&self) -> Value {
        let manifest = self.package.manifest();
        json!({"status":"consent","widgetId":self.id,"plugin":manifest.name,
            "permissions":manifest.permissions,"confirmationSeconds":CONFIRMATION_TIMEOUT.as_secs(),
            "lifetimeSeconds":WIDGET_LIFETIME.as_secs()})
    }

    fn current(&self) -> Result<(), CallError> {
        if Instant::now() >= self.deadline {
            Err("gui_permission_expired".into())
        } else {
            Ok(())
        }
    }

    fn check_grant(
        &self,
        read: impl FnOnce(&[u8; 32]) -> Result<Option<Vec<Capability>>, &'static str>,
    ) -> Result<Option<Vec<Capability>>, &'static str> {
        let selected = if self.remembered {
            let selected = read(self.package.sha256())?;
            if selected.as_deref() != Some(&self.selected) {
                return Err("gui_permission_state_changed");
            }
            selected
        } else {
            None
        };
        // A protected read can block past the original deadline.
        self.current().map_err(|error| error.code())?;
        Ok(selected)
    }

    fn maintenance_at(&self) -> Instant {
        if !self.remembered {
            return self.deadline;
        }
        let renewal = self
            .deadline
            .checked_sub(RENEW_BEFORE)
            .unwrap_or(self.deadline);
        // Renewal rotates the host generation. A pending action and its device
        // permit must finish under the original generation and deadline.
        self.pending_device
            .as_ref()
            .map_or(renewal, |pending| renewal.max(pending.deadline))
    }

    fn refresh_local(
        &mut self,
        store: Option<&impl ApprovalStore>,
        now: Instant,
    ) -> Result<(), CallError> {
        let selected = self
            .check_grant(|digest| store.ok_or("gui_permission_state_unavailable")?.get(digest))?;
        if let Some(selected) = selected
            && now >= self.maintenance_at()
        {
            self.pending_device = None;
            self.widget
                .as_ref()
                .ok_or("gui_widget_unavailable")?
                .snapshot(&self.host)?;
            self.current()?;
            self.grant(&selected, Instant::now() + WIDGET_LIFETIME)?;
            self.widget
                .as_mut()
                .ok_or("gui_widget_unavailable")?
                .renew_authorization(&self.host)?;
        }
        Ok(())
    }

    fn evaluate(&self, input: &str) -> Result<String, CallError> {
        let payload = execute_authorized(
            &self.host,
            &self.package.manifest().name,
            Capability::Echo,
            || {
                ekdys_executor::execute(
                    WorkerCommand::new(self.worker),
                    self.package.program(),
                    input,
                    Duration::from_secs(1),
                    &Cancellation::default(),
                    &mut ExecutionReport::default(),
                )
                .map_err(CallError::from)
            },
        )?;
        Ok(payload.to_string())
    }

    fn action_with(
        &mut self,
        request: WidgetAction,
        evaluate: impl FnOnce(&Self, &str) -> Result<String, CallError>,
    ) -> Result<Value, CallError> {
        let WidgetAction {
            revision,
            action,
            value,
            quote,
            device,
            background,
            ..
        } = request;
        let action = action.as_str();
        self.current()?;
        let mut widget = self.widget.take().ok_or("gui_widget_unavailable")?;
        let pending = self
            .pending_device
            .take()
            .filter(|p| p.background == background);
        let result = (|| {
            if let Some(reply) = device.as_ref().filter(|r| r.system_allowed()) {
                widget.snapshot(&self.host)?;
                let allowed = if value.is_some() || quote.is_some() || revision != widget.revision()
                {
                    Err("device_request_stale")
                } else {
                    pending
                        .ok_or("device_request_stale")
                        .and_then(|request| request.allow(self, revision, action, reply))
                };
                return Ok(Some(
                    allowed.unwrap_or_else(|code| self.action_rejected(revision, code)),
                ));
            }
            let completing = device.is_some();
            let is_button = value.is_none();
            let prepared = match (device, value) {
                (Some(reply), None) if quote.is_none() => pending
                    .ok_or("device_request_stale")
                    .and_then(|request| request.complete(self, revision, action, reply)),
                (Some(_), _) => Err("device_result_invalid"),
                (None, Some(value)) => {
                    widget.submit_with_quote(&self.host, revision, action, value, quote)
                }
                (None, None) if quote.is_some() => Err("widget_quote_invalid"),
                (None, None) => widget.action(&self.host, revision, action),
            };
            let mut ticket = match prepared {
                Ok(ticket) => ticket,
                Err(code)
                    if revision == widget.revision()
                        && matches!(
                            code,
                            "device_request_stale"
                                | "device_permission_denied"
                                | "device_result_invalid"
                                | "device_request_expired"
                                | "widget_action_unknown"
                                | "widget_input_unknown"
                                | "widget_input_invalid"
                                | "widget_input_blocked"
                                | "widget_item_unknown"
                                | "widget_navigation_unknown"
                                | "widget_quote_invalid"
                                | "widget_setting_invalid"
                        ) =>
                {
                    self.current()?;
                    widget.snapshot(&self.host)?;
                    return Ok(Some(self.action_rejected(revision, code)));
                }
                Err(code) => return Err(CallError::from(code)),
            };
            if !completing {
                let view = widget.snapshot(&self.host)?.view();
                let https = view.https_argument(action);
                let operation = https.map(|_| Capability::HttpsRequest).or_else(|| {
                    view.actions()
                        .iter()
                        .find(|item| item.id() == action)
                        .and_then(|item| item.device())
                });
                // A denied optional request still lets a navigation button render its page.
                if operation == Some(Capability::HttpsRequest)
                    && is_button
                    && !self.selected.contains(&Capability::HttpsRequest)
                    && self
                        .package
                        .manifest()
                        .permissions
                        .iter()
                        .any(|permission| {
                            permission.capability == Capability::HttpsRequest
                                && !permission.required
                        })
                {
                    ticket.device_result = Some(json!({"status":"denied"}));
                } else if let Some(capability) = operation {
                    let text = if capability == Capability::ClipboardWrite {
                        Some(view.text().to_owned())
                    } else {
                        https.map(str::to_owned)
                    };
                    return self
                        .start_device(revision, action, capability, ticket, text, background)
                        .map(Some);
                }
            }
            use crate::host::widget::WidgetActionResult;
            match widget.dispatch(&self.host, ticket, |input| evaluate(self, input)) {
                Ok(WidgetActionResult::AttachmentPart(part)) => Ok(Some(json!({
                    "status":"attachment_part", "widgetId":self.id, "revision":revision, "value":part.as_str(),
                }))),
                Ok(WidgetActionResult::AttachmentStaged) => Ok(Some(json!({
                    "status":"attachment_staged","widgetId":self.id,"revision":revision,
                }))),
                Ok(WidgetActionResult::View) => Ok(None),
                Err(error)
                    if matches!(
                        error.code(),
                        "widget_action_declined" | "file_transfer_too_large"
                    ) =>
                {
                    self.current()?;
                    widget.snapshot(&self.host)?;
                    Ok(Some(self.action_rejected(revision, error.code())))
                }
                Err(error) => Err(error),
            }
        })();
        self.widget = Some(widget);
        match result? {
            Some(response) => Ok(response),
            None => self.view_response(),
        }
    }

    fn action_rejected(&self, revision: u64, code: &str) -> Value {
        json!({"status":"action_rejected","widgetId":self.id,"revision":revision,"code":code})
    }

    fn mount(&mut self) -> Result<Value, CallError> {
        self.mount_with(Self::evaluate)
    }

    fn mount_with(
        &mut self,
        evaluate: impl FnOnce(&Self, &str) -> Result<String, CallError>,
    ) -> Result<Value, CallError> {
        let id = &self.package.manifest().name;
        self.host.enable(id).map_err(|e| e.code())?;
        self.widget = Some(WidgetSession::mount(&self.host, id, |input| {
            evaluate(self, input)
        })?);
        self.view_response()
    }

    fn grant(&mut self, selected: &[Capability], deadline: Instant) -> Result<(), CallError> {
        let manifest = self.package.manifest();
        validate_selection(manifest, selected)?;
        for capability in selected
            .iter()
            .copied()
            .chain(manifest.has_client_widget().then_some(Capability::Echo))
        {
            self.host
                .decide(
                    &manifest.name,
                    capability,
                    Consent::Allow,
                    deadline.saturating_duration_since(Instant::now()),
                )
                .map_err(|e| e.code())?;
        }
        self.selected = selected.to_vec();
        self.deadline = deadline;
        Ok(())
    }

    fn view_response(&self) -> Result<Value, CallError> {
        self.current()?;
        let widget = self.widget.as_ref().ok_or("gui_widget_unavailable")?;
        let snapshot = widget.snapshot(&self.host)?;
        Ok(
            json!({"status":"view", "widgetId":self.id, "revision":widget.revision(), "view":snapshot.view()}),
        )
    }
}

/// No plugin or worker exists until an explicit open request is accepted.
trait ApprovalStore {
    fn get(&self, digest: &[u8; 32]) -> Result<Option<Vec<Capability>>, &'static str>;
    fn update(&self, digest: &[u8; 32], capabilities: &[Capability]) -> Result<(), &'static str>;
    fn revoke_packages(&self, digests: &[[u8; 32]]) -> Result<(), &'static str>;
}

impl ApprovalStore for std::convert::Infallible {
    fn get(&self, _: &[u8; 32]) -> Result<Option<Vec<Capability>>, &'static str> {
        match *self {}
    }

    fn update(&self, _: &[u8; 32], _: &[Capability]) -> Result<(), &'static str> {
        match *self {}
    }

    fn revoke_packages(&self, _: &[[u8; 32]]) -> Result<(), &'static str> {
        match *self {}
    }
}

#[cfg(unix)]
impl ApprovalStore for SharedDecisions<'_> {
    fn get(&self, digest: &[u8; 32]) -> Result<Option<Vec<Capability>>, &'static str> {
        self.get(digest)
    }

    fn update(&self, digest: &[u8; 32], capabilities: &[Capability]) -> Result<(), &'static str> {
        self.update(digest, capabilities)
    }

    fn revoke_packages(&self, digests: &[[u8; 32]]) -> Result<(), &'static str> {
        self.revoke_packages(digests)
    }
}

struct LocalSelection {
    sequence: u64,
    expires: Instant,
    package: Package,
    archive: Option<String>,
}

impl LocalSelection {
    fn report(&self) -> Value {
        json!({"status": "plugin_selection", "package": packages::inspection(&self.package, self.archive.as_deref())})
    }

    fn install(
        &self,
        library: &library::Library,
        expected: Option<&str>,
        control: &packages::Control<'_>,
    ) -> Result<Value, &'static str> {
        if let Some(sha256) = &self.archive {
            if expected.is_some_and(|value| value != sha256) {
                return Err("package_archive_reference_mismatch");
            }
            library.install(
                &self.package,
                &Origin::Archive {
                    sha256: sha256.clone(),
                },
                None,
                control,
            )?;
        } else {
            library.install(&self.package, &Origin::Local, expected, control)?;
        }
        Ok(json!({"status": "plugin_changed"}))
    }
}

struct Connection<'a, D> {
    active: Option<Runtime<'a>>,
    windows: HashMap<u64, Runtime<'a>>,
    worker: &'a Path,
    library: Option<library::Library>,
    approvals: HashMap<[u8; 32], (Vec<Capability>, Instant)>,
    remembered: Option<D>,
    update: Option<updates::Candidate>,
}
fn forget_package_permissions(
    library: &library::Library,
    remembered: Option<&impl ApprovalStore>,
    hashes: &[[u8; 32]],
) -> Result<(), &'static str> {
    match remembered {
        Some(store) => store.revoke_packages(hashes),
        None if library.requires_approval_custody()? => Err("gui_permission_state_unavailable"),
        None => Ok(()),
    }
}

impl<D: ApprovalStore> Connection<'_, D> {
    fn release_expired(&mut self, now: Instant) -> Option<Instant> {
        self.approvals.retain(|_, (_, deadline)| *deadline > now);
        self.update.take_if(|candidate| candidate.expires <= now);
        let retain = |runtime: &mut Runtime<'_>| {
            if now >= runtime.deadline {
                return false;
            }
            if now < runtime.maintenance_at() {
                return true;
            }
            runtime.refresh_local(self.remembered.as_ref(), now).is_ok()
        };
        self.active.take_if(|runtime| !retain(runtime));
        self.windows.retain(|_, runtime| retain(runtime));
        self.active
            .iter()
            .chain(self.windows.values())
            .map(Runtime::maintenance_at)
            .chain(self.update.iter().map(|candidate| candidate.expires))
            .chain(self.approvals.values().map(|(_, deadline)| *deadline))
            .min()
    }

    fn library(&self) -> Result<&library::Library, &'static str> {
        self.library.as_ref().ok_or("plugin_library_unavailable")
    }

    fn update(
        &mut self,
        digest: &str,
        expected: &str,
        control: &packages::Control<'_>,
    ) -> Result<Value, CallError> {
        let candidate = self
            .update
            .take()
            .filter(|candidate| candidate.matches(digest, expected))
            .ok_or("plugin_update_stale")?;
        let selected =
            ekdys_core::encoding::parse_hex::<32>(digest).ok_or("plugin_update_stale")?;
        let library = self.library.as_ref().ok_or("plugin_library_unavailable")?;
        let hashes = [selected, *candidate.package.sha256()];
        library.replace(
            digest,
            &candidate.package,
            &candidate.origin,
            control,
            || {
                if !candidate.matches(digest, expected) {
                    return Err("plugin_update_stale");
                }
                forget_package_permissions(library, self.remembered.as_ref(), &hashes)?;
                self.approvals.retain(|hash, _| !hashes.contains(hash));
                self.windows
                    .retain(|_, runtime| !hashes.contains(runtime.package.sha256()));
                if self
                    .active
                    .as_ref()
                    .is_some_and(|runtime| hashes.contains(runtime.package.sha256()))
                {
                    self.active = None;
                }
                Ok(())
            },
        )?;
        Ok(json!({"status":"plugin_changed"}))
    }

    fn plugin_storage(
        &mut self,
        digest: &str,
        clear: Option<library::StorageKind>,
    ) -> Result<Value, CallError> {
        let library = self.library()?;
        let (manifest, package_bytes) = library.installed_metadata(digest)?;
        let _selection = if clear.is_some() {
            if self
                .active
                .iter()
                .chain(self.windows.values())
                .any(|active| active.package.manifest().name == manifest.name)
            {
                return Err("plugin_storage_in_use".into());
            }
            Some(library.lock_package_change(digest).map_err(|error| {
                if error == "plugin_library_busy" {
                    "plugin_storage_in_use"
                } else {
                    error
                }
            })?)
        } else {
            None
        };
        let (data_bytes, mut cache_bytes) = library.plugin_storage(digest, clear)?;
        if let Some(candidate) = self
            .update
            .as_ref()
            .filter(|candidate| candidate.previous == digest)
        {
            if clear == Some(library::StorageKind::Cache) {
                self.update = None;
            } else {
                cache_bytes += candidate.package.byte_len() as u64;
            }
        }
        if data_bytes + cache_bytes + package_bytes as u64 > ekdys_core::MAX_SAFE_INTEGER {
            return Err("plugin_storage_invalid".into());
        }
        Ok(
            json!({"status":"plugin_storage", "packageBytes":package_bytes,
            "dataBytes":data_bytes, "cacheBytes":cache_bytes}),
        )
    }

    fn manage(&mut self, operation: Operation, sequence: u64) -> Result<Value, CallError> {
        match operation {
            Operation::PluginList { cursor } => Ok(self.library()?.list(sequence, cursor)?),
            Operation::PluginLogo { sha256 } => {
                let logo = self.library()?.logo(&sha256)?;
                Ok(
                    json!({"status":"plugin_logo", "sha256":sha256, "png":logo.as_deref().map(ekdys_core::encoding::encode_hex)}),
                )
            }
            Operation::PluginAbout { sha256 } => {
                let manifest = self.library()?.installed_manifest(&sha256)?;
                Ok(json!({"status": "plugin_about", "name": manifest.name,
                    "version": manifest.version,
                    "author": manifest.author, "description": manifest.description,
                    "repository": manifest.repository}))
            }
            Operation::PluginStorage { sha256 } => self.plugin_storage(&sha256, None),
            Operation::PluginClearStorage { sha256, kind } => {
                self.plugin_storage(&sha256, Some(kind))
            }
            Operation::PluginUninstall { ref sha256 } | Operation::PluginRevoke { ref sha256 } => {
                let digest =
                    ekdys_core::encoding::parse_hex(sha256).ok_or("package_reference_invalid")?;
                let library = self.library.as_ref().ok_or("plugin_library_unavailable")?;
                let mut release_sessions = || {
                    self.approvals.remove(&digest);
                    self.windows
                        .retain(|_, runtime| runtime.package.sha256() != &digest);
                    if self
                        .active
                        .as_ref()
                        .is_some_and(|active| active.package.sha256() == &digest)
                    {
                        self.active = None;
                    }
                };
                let uninstall = matches!(operation, Operation::PluginUninstall { .. });
                if uninstall {
                    library.uninstall(sha256, || {
                        release_sessions();
                        forget_package_permissions(library, self.remembered.as_ref(), &[digest])?;
                        self.update = None;
                        Ok(())
                    })?;
                } else {
                    library.installed_manifest(sha256)?;
                    let _change = library.lock_package_change(sha256)?;
                    release_sessions();
                    if let Some(store) = &self.remembered {
                        store.update(&digest, &[])?;
                    }
                }
                Ok(json!({"status": "plugin_changed"}))
            }
            _ => self.perform(operation, sequence),
        }
    }

    fn open(
        &mut self,
        sequence: u64,
        mode: OpenMode,
        load: impl FnOnce() -> Result<Package, &'static str>,
    ) -> Result<Value, CallError> {
        self.open_with_progress(sequence, mode, load, || Ok(()))
    }

    fn open_with_progress(
        &mut self,
        sequence: u64,
        mode: OpenMode,
        load: impl FnOnce() -> Result<Package, &'static str>,
        starting: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<Value, CallError> {
        let installed = mode != OpenMode::Direct;
        let package = load()?;
        if self
            .windows
            .values()
            .any(|other| other.package.manifest().name == package.manifest().name)
        {
            return Err("gui_widget_stale".into());
        }
        self.active = None;
        let mut runtime = Runtime::new(package, self.worker, sequence, installed)?;
        let persistent = if installed {
            self.remembered
                .as_ref()
                .map(|store| store.get(runtime.package.sha256()))
                .transpose()?
                .flatten()
        } else {
            None
        };
        let reusable = if mode == OpenMode::Installed {
            runtime.remembered = persistent.is_some();
            persistent
                .as_ref()
                .map(|selected| (selected.clone(), Instant::now() + WIDGET_LIFETIME))
                .or_else(|| {
                    self.approvals
                        .get(runtime.package.sha256())
                        .filter(|(_, deadline)| {
                            deadline.saturating_duration_since(Instant::now()).as_secs() >= 4
                        })
                        .cloned()
                })
        } else {
            None
        };
        let reusable = reusable.or_else(|| {
            (installed
                && runtime.package.manifest().has_client_widget()
                && runtime.package.manifest().permissions.is_empty())
            .then(|| (vec![], Instant::now() + WIDGET_LIFETIME))
        });
        let response = if let Some((selected, deadline)) = reusable {
            starting()?;
            runtime.grant(&selected, deadline)?;
            let mut response = runtime.mount()?;
            response["plugin"] = runtime.package.manifest().name.as_str().into();
            response["lifetimeSeconds"] = deadline
                .saturating_duration_since(Instant::now())
                .as_secs()
                .into();
            if runtime.remembered {
                runtime.refresh_local(self.remembered.as_ref(), Instant::now())?;
                response["remembered"] = true.into();
            }
            response
        } else {
            let mut response = runtime.description();
            if runtime.installed && self.remembered.is_some() {
                response["canRemember"] = true.into();
            }
            if mode == OpenMode::Review {
                let session = self.approvals.get(runtime.package.sha256());
                response["granted"] = json!(
                    persistent
                        .as_ref()
                        .or_else(|| session.map(|(selected, _)| selected))
                        .map_or(&[][..], Vec::as_slice)
                );
                if persistent.is_some() {
                    response["remembered"] = true.into();
                }
            }
            response
        };
        self.active = Some(runtime);
        Ok(response)
    }

    fn consent(
        &mut self,
        selected: Option<Vec<Capability>>,
        remember: bool,
    ) -> Result<Value, CallError> {
        let pending = self.active.as_ref().ok_or("gui_widget_unavailable")?;
        if pending.widget.is_some() {
            return Err("gui_consent_already_resolved".into());
        }
        // Only an accepted selection replaces an established decision. The
        // candidate is consumed even if it expires or cannot be approved.
        let mut active = self.active.take().ok_or("gui_widget_unavailable")?;
        active.current()?;
        let Some(selected) = selected else {
            return Ok(json!({"status":"declined","widgetId":active.id}));
        };
        if remember && (selected.is_empty() || !active.installed || self.remembered.is_none()) {
            return Err("gui_permission_state_unavailable".into());
        }
        let deadline = Instant::now() + WIDGET_LIFETIME;
        active.grant(&selected, deadline)?;
        let digest = *active.package.sha256();
        if active.installed {
            if let Some(store) = &mut self.remembered {
                // An explicit session approval replaces a previous long-term
                // decision through the same protected commit path.
                store.update(&digest, if remember { &selected } else { &[] })?;
            }
            self.approvals.remove(&digest);
        }
        active.remembered = remember;
        let response = active.mount()?;
        if remember {
            active.refresh_local(self.remembered.as_ref(), Instant::now())?;
        } else if active.installed {
            self.approvals.insert(digest, (selected, deadline));
        }
        self.active = Some(active);
        Ok(response)
    }

    fn check_active(&mut self) -> Result<(), CallError> {
        let active = self.active.as_mut().ok_or("gui_widget_unavailable")?;
        let result = active.refresh_local(self.remembered.as_ref(), Instant::now());
        if result.is_err() {
            self.active = None;
        }
        result
    }

    fn with_active(
        &mut self,
        operation: impl FnOnce(&mut Runtime<'_>) -> Result<Value, CallError>,
    ) -> Result<Value, CallError> {
        self.check_active()?;
        let result = operation(self.active.as_mut().expect("checked active"));
        if result.is_ok() {
            self.check_active()?;
        } else if result
            .as_ref()
            .is_err_and(|error| error.code() == "gui_permission_expired")
        {
            self.active = None;
        }
        result
    }

    fn perform(&mut self, operation: Operation, sequence: u64) -> Result<Value, CallError> {
        let selected = match &operation {
            Operation::Consent(WidgetConsent { widget_id, .. })
            | Operation::Action(WidgetAction { widget_id, .. })
            | Operation::MediaRead(MediaRead { widget_id, .. })
            | Operation::Separate { widget_id }
            | Operation::Revoke { widget_id }
            | Operation::Close { widget_id } => Some(*widget_id),
            _ => None,
        };
        if let Some(id) = selected
            && let Some(runtime) = self.windows.remove(&id)
        {
            let main = self.active.replace(runtime);
            let result = self.perform(operation, sequence);
            if let Some(window) = self.active.take() {
                self.windows.insert(id, window);
            }
            self.active = main;
            return result;
        }
        if let Some(id) = selected {
            let separate = matches!(operation, Operation::Separate { .. });
            let runtime = self.active.as_ref().ok_or(if separate {
                "gui_widget_stale"
            } else {
                "gui_widget_unavailable"
            })?;
            if runtime.id != id || (separate && !runtime.installed) {
                return Err("gui_widget_stale".into());
            }
        }
        match operation {
            Operation::Separate { widget_id } => {
                self.check_active()?;
                self.windows
                    .insert(widget_id, self.active.take().expect("checked active"));
                Ok(json!({"status":"separated","widgetId":widget_id}))
            }
            Operation::Open { directory } => self.open(sequence, OpenMode::Direct, || {
                let directory = Path::new(&directory);
                if !directory.is_absolute() {
                    return Err("gui_absolute_paths_required");
                }
                Package::read(directory)
            }),
            Operation::OpenSelected { .. } => Err("gui_operation_invalid".into()),
            Operation::Shutdown {} => {
                self.windows.clear();
                self.active = None;
                Ok(json!({"status":"closed"}))
            }
            Operation::Close { .. } => {
                self.active = None;
                Ok(json!({"status":"ready"}))
            }
            Operation::Revoke { .. } => {
                if let Some(active) = self.active.take() {
                    let digest = active.package.sha256();
                    self.approvals.remove(digest);
                    if active.installed
                        && let Some(store) = &mut self.remembered
                    {
                        store.update(digest, &[])?;
                    }
                }
                Ok(json!({"status":"revoked","widgetId":selected}))
            }
            Operation::Consent(WidgetConsent {
                selected, remember, ..
            }) => self.consent(selected, remember),
            Operation::Action(request) if request.background => Err("gui_background_denied".into()),
            Operation::Action(request) => {
                self.with_active(|active| active.action_with(request, Runtime::evaluate))
            }
            Operation::MediaRead(request) => self.with_active(|active| active.read_media(request)),
            _ => Err("gui_operation_invalid".into()),
        }
    }
}

pub fn run(worker: &Path, library: Option<&Path>) -> Result<(), CallError> {
    #[cfg(unix)]
    let approvals = None::<SharedDecisions<'_>>;
    #[cfg(windows)]
    let approvals = None::<std::convert::Infallible>;
    run_gui(Channel::stdio()?, worker, library, approvals, false)
}

#[cfg(unix)]
pub fn run_shared(
    worker: &Path,
    library: &Path,
    keeper: std::os::fd::BorrowedFd<'_>,
) -> Result<(), CallError> {
    let channel = Channel::stdio()?;
    let remembered =
        SharedDecisions::new(library, keeper).map_err(|code| reject_startup(&channel, code))?;
    run_gui(channel, worker, Some(library), Some(remembered), false)
}

fn reject_startup(channel: &Channel, code: &'static str) -> CallError {
    // The launcher has proved custody of the channel. No session was issued.
    channel
        .send(
            &json!({"status": "error", "code": code}),
            Instant::now() + REQUEST_TIMEOUT,
        )
        .err()
        .unwrap_or(code)
        .into()
}

fn open_library(
    path: Option<&Path>,
    has_approval_custody: bool,
) -> Result<Option<library::Library>, &'static str> {
    let library = path.map(library::Library::open).transpose()?;
    if !has_approval_custody
        && let Some(library) = &library
        && library.requires_approval_custody()?
    {
        return Err("gui_permission_state_unavailable");
    }
    Ok(library)
}

fn run_gui(
    channel: Channel,
    worker: &Path,
    path: Option<&Path>,
    remembered: Option<impl ApprovalStore>,
    preview: bool,
) -> Result<(), CallError> {
    let library =
        open_library(path, remembered.is_some()).map_err(|code| reject_startup(&channel, code))?;
    let mut capabilities = vec!["widget.echo"];
    if preview {
        capabilities.push("widget.preview");
    }
    if library.is_some() {
        capabilities.push("plugin.library");
    }
    if remembered.is_some() {
        capabilities.push("plugin.approvals");
    }
    let mut random = [0u8; 32];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| "gui_random_unavailable")?;
    let session = ekdys_core::encoding::encode_hex(&random);
    channel.send(
        &json!({"version":1,"session":session,"cliVersion":env!("CARGO_PKG_VERSION"),
        "capabilities":capabilities}),
        Instant::now() + REQUEST_TIMEOUT,
    )?;
    let mut connection = Connection {
        active: None,
        windows: HashMap::new(),
        worker,
        library,
        approvals: HashMap::new(),
        remembered,
        update: None,
    };
    let mut selection: Option<LocalSelection> = None;
    let mut administration: Option<preview::Administration> = None;
    for sequence in 1..=MAX_SEQUENCE {
        let Some((text, started)) = channel.receive(
            REQUEST_TIMEOUT,
            connection
                .active
                .iter()
                .chain(connection.windows.values())
                .any(|runtime| {
                    runtime
                        .pending_device
                        .as_ref()
                        .is_some_and(device::Pending::accepts_large_result)
                }),
            || {
                let now = Instant::now();
                selection.take_if(|item| item.expires <= now);
                administration.take_if(|item| item.deadline <= now);
                connection
                    .release_expired(now)
                    .into_iter()
                    .chain(selection.iter().map(|item| item.expires))
                    .chain(administration.iter().map(|item| item.deadline))
                    .min()
            },
        )?
        else {
            return Ok(());
        };
        let (operation, progress) = request(&text, &session, sequence)?;
        if preview && !preview::allowed(&operation)
            || !preview
                && matches!(
                    operation,
                    Operation::Preview { .. }
                        | Operation::PreviewReset { .. }
                        | Operation::PreviewCommand { .. }
                )
        {
            return Err("gui_operation_invalid".into());
        }
        let closing = matches!(operation, Operation::Shutdown {});
        let network = matches!(
            operation,
            Operation::PluginInstallNetwork { .. }
                | Operation::ServerPluginCheckUpdate { .. }
                | Operation::PluginCheckUpdate { .. }
                | Operation::ServerProfile {
                    expected_origin: Some(_),
                    ..
                }
        );
        let package_operation = matches!(
            operation,
            Operation::Preview { .. }
                | Operation::PreviewReset { .. }
                | Operation::OpenSelected { .. }
                | Operation::PluginSelectLocal { .. }
                | Operation::PluginSelectArchive { .. }
                | Operation::PluginSelectFiles { .. }
                | Operation::PluginInstallSelection { .. }
                | Operation::PluginUpdate { .. }
                | Operation::PluginEnable { .. }
        );
        let input_deadline = started
            + if package_operation {
                packages::ACQUISITION_TIMEOUT
            } else {
                REQUEST_TIMEOUT
            };
        let last_activity = std::cell::Cell::new(started);
        let activity = || {
            let now = Instant::now();
            if now.duration_since(last_activity.get()) >= packages::ACQUISITION_TIMEOUT / 3 {
                channel.send(
                    &json!({"status":"plugin_active", "sequence":sequence}),
                    now + REQUEST_TIMEOUT,
                )?;
                last_activity.set(now);
            }
            Ok(())
        };
        let report = |stage, bytes: Option<(usize, usize)>| {
            let mut frame = json!({"status":"plugin_progress","sequence":sequence,"stage":stage});
            if let Some((received, total)) = bytes {
                frame["received"] = received.into();
                frame["total"] = total.into();
            }
            channel.send(&frame, Instant::now() + REQUEST_TIMEOUT)
        };
        let cancelled = || !channel.input_is_idle();
        let package_control = |deadline| {
            packages::Control::until(deadline, &cancelled)
                .with_progress(progress.then_some(&report))
                .with_activity(&activity)
        };
        if matches!(
            operation,
            Operation::PluginSelectLocal { .. }
                | Operation::PluginSelectArchive { .. }
                | Operation::PluginSelectFiles { .. }
        ) {
            selection = None;
        }
        let mut select = |package: Package, archive| {
            let selected = selection.insert(LocalSelection {
                sequence,
                expires: Instant::now() + SELECTION_LIFETIME,
                package,
                archive,
            });
            selected.report()
        };
        let result = match operation {
            Operation::MediaInspect(request) => request.run(&channel, sequence, input_deadline)?,
            Operation::PreviewReset { widget_id, locale } => {
                connection.reset_preview(&mut administration, sequence, widget_id, locale)
            }
            Operation::PreviewCommand { widget_id, command } => {
                preview::command(administration.as_mut(), worker, widget_id, command)
            }
            Operation::Close { widget_id } if administration.is_some() => {
                preview::close(&mut administration, widget_id)
            }
            Operation::PluginEnable { sha256, review } => {
                let control = package_control(input_deadline);
                (|| {
                    control.check()?;
                    control.stage(packages::Stage::Verifying)?;
                    let package = connection.library()?.selected(&sha256)?;
                    control.check()?;
                    if !supports_widget(package.manifest()) {
                        return Err("gui_widget_capabilities_unsupported".into());
                    }
                    let mode = if review {
                        OpenMode::Review
                    } else {
                        OpenMode::Installed
                    };
                    connection.open_with_progress(
                        sequence,
                        mode,
                        || Ok(package),
                        || {
                            control.check()?;
                            control.stage(packages::Stage::Starting)
                        },
                    )
                })()
            }
            Operation::Preview {
                manifest_bytes,
                source_bytes,
                resource_bytes,
                ..
            }
            | Operation::OpenSelected {
                manifest_bytes,
                source_bytes,
                resource_bytes,
            }
            | Operation::PluginSelectFiles {
                manifest_bytes,
                source_bytes,
                resource_bytes,
                ..
            } => {
                if !(1..=MAX_MANIFEST_BYTES).contains(&manifest_bytes)
                    || !(1..=MAX_SOURCE_BYTES).contains(&source_bytes)
                    || resource_bytes > MAX_EXACT_BYTES
                {
                    return Err("gui_package_size".into());
                }
                let manifest = channel.read_text(manifest_bytes, input_deadline)?;
                let source = channel.read_text(source_bytes, input_deadline)?;
                let control = package_control(input_deadline);
                let package = channel.receive_body(sequence, resource_bytes, |fill| {
                    Package::read_with_resources(
                        manifest,
                        |_| Ok(source),
                        |writer| {
                            if writer.layout().total() != resource_bytes {
                                return Err("package_resources_invalid");
                            }
                            for part in writer.layout().packs() {
                                writer.receive(&part.name, part.bytes, &mut *fill)?;
                            }
                            Ok(())
                        },
                        &|| control.advance(),
                    )
                })?;
                if let Operation::Preview { locale, .. } = operation {
                    package.map_err(CallError::from).and_then(|package| {
                        connection.present_preview(
                            &mut administration,
                            sequence,
                            Arc::new(package),
                            false,
                            locale,
                        )
                    })
                } else if let Operation::PluginSelectFiles { sha256, .. } = operation {
                    (|| {
                        connection.library()?;
                        let package = package?;
                        if let Some(expected) = sha256 {
                            package.require_sha256(&expected)?;
                        }
                        Ok::<_, &'static str>(select(package, None))
                    })()
                    .map_err(CallError::from)
                } else {
                    connection.open(sequence, OpenMode::Direct, || package)
                }
            }
            Operation::PluginSelectArchive {
                archive_bytes,
                sha256,
            } => {
                if !(1..=MAX_EXACT_BYTES).contains(&archive_bytes) {
                    return Err("gui_package_size".into());
                }
                let control = package_control(input_deadline);
                let archive = channel.receive_body(sequence, archive_bytes, |fill| {
                    HashedPayload::receive(archive_bytes, |chunk| {
                        fill(chunk)?;
                        control.advance()
                    })
                })?;
                (|| {
                    connection.library()?;
                    let (package, archive_digest) =
                        Package::load_archive_payload(archive?, sha256.as_deref(), &|| {
                            control.advance()
                        })?;
                    Ok::<_, &'static str>(select(
                        package,
                        Some(ekdys_core::encoding::encode_hex(&archive_digest)),
                    ))
                })()
                .map_err(CallError::from)
            }
            Operation::PluginSelectLocal {
                path,
                archive,
                sha256,
            } => (|| {
                connection.library()?;
                let path = Path::new(&path);
                if !path.is_absolute() {
                    return Err("gui_absolute_paths_required");
                }
                let control = package_control(input_deadline);
                if archive {
                    let (package, hash) =
                        Package::read_archive(path, sha256.as_deref(), &|| control.advance())?;
                    Ok(select(
                        package,
                        Some(ekdys_core::encoding::encode_hex(&hash)),
                    ))
                } else {
                    let package = Package::read_checked(path, &|| control.advance())?;
                    if let Some(expected) = sha256 {
                        package.require_sha256(&expected)?;
                    }
                    Ok(select(package, None))
                }
            })()
            .map_err(CallError::from),
            Operation::PluginInstallSelection {
                selection: id,
                sha256,
            } => (|| {
                let selected = selection
                    .take_if(|item| item.sequence == id)
                    .filter(|item| item.expires > Instant::now())
                    .ok_or("package_selection_invalid")?;
                let result = selected.install(
                    connection.library()?,
                    sha256.as_deref(),
                    &package_control(input_deadline),
                )?;
                Ok::<_, &'static str>(result)
            })()
            .map_err(CallError::from),
            Operation::PluginDiscardSelection { selection: id } => {
                selection.take_if(|item| item.sequence == id);
                Ok(json!({"status":"plugin_discarded"}))
            }
            Operation::PluginInstallNetwork { url, sha256 } => {
                let transport_deadline = started + packages::ACQUISITION_TIMEOUT;
                let control = package_control(transport_deadline);
                (|| {
                    connection.library()?;
                    let (origin, package) =
                        packages::acquire_client(&url, sha256.as_deref(), &control)?;
                    connection
                        .library()?
                        .install(&package, &origin, None, &control)?;
                    Ok::<_, &'static str>(json!({"status": "plugin_changed"}))
                })()
                .map_err(CallError::from)
            }
            Operation::ServerPluginCheckUpdate {
                name,
                sha256,
                repository,
                version,
            } => {
                let control = package_control(started + packages::ACQUISITION_TIMEOUT);
                packages::check_server_update(&name, &sha256, &repository, &version, &control)
                    .map_err(CallError::from)
            }
            Operation::PluginCheckUpdate { sha256 } => {
                connection.update = None;
                let control = package_control(started + packages::ACQUISITION_TIMEOUT);
                (|| {
                    let (response, candidate) =
                        updates::Candidate::check(connection.library()?, sha256, &control)?;
                    connection.update = candidate;
                    Ok::<_, &'static str>(response)
                })()
                .map_err(CallError::from)
            }
            Operation::PluginUpdate { sha256, candidate } => {
                let control = package_control(input_deadline);
                connection.update(&sha256, &candidate, &control)
            }
            Operation::ServerProfile {
                bytes,
                expected_origin,
                discover_services,
            } => {
                if !(1..=crate::server_profile::MAX_PROFILE_BYTES).contains(&bytes) {
                    return Err("server_request_invalid".into());
                }
                let body = channel.read_bytes(bytes, input_deadline)?;
                let end = if expected_origin.is_some() {
                    started + crate::server_profile::PROBE_TIMEOUT
                } else {
                    input_deadline
                };
                let control = crate::server_profile::Control::new(end, &cancelled);
                crate::server_profile::public_profile_response(
                    &body,
                    expected_origin.as_deref(),
                    discover_services,
                    &control,
                )
                .map_err(CallError::from)
            }
            operation => connection.manage(operation, sequence),
        };
        let mut response = match result {
            Ok(response) => response,
            Err(error) => json!({"status":"error","code":error.code()}),
        };
        response["sequence"] = sequence.into();
        let output_deadline = if package_operation || network {
            Instant::now() + REQUEST_TIMEOUT
        } else if matches!(
            response["status"].as_str(),
            Some(
                "view"
                    | "action_rejected"
                    | "device_request"
                    | "device_ready"
                    | "media_info"
                    | "media_data"
            )
        ) {
            response["widgetId"]
                .as_u64()
                .and_then(|id| {
                    connection
                        .windows
                        .get(&id)
                        .or_else(|| connection.active.as_ref().filter(|r| r.id == id))
                })
                .map_or(input_deadline, |runtime| {
                    input_deadline.min(runtime.deadline)
                })
        } else {
            input_deadline
        };
        channel.send(&response, output_deadline)?;
        if closing {
            return Ok(());
        }
    }
    Err("gui_sequence_exhausted".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_list_only_accepts_a_complete_object_cursor() {
        let parse = |request| serde_json::from_value::<Operation>(request);
        assert!(matches!(
            parse(json!({"operation": "plugin_list"})),
            Ok(Operation::PluginList { cursor: None })
        ));
        let snapshot = "a".repeat(64);
        assert!(matches!(
            parse(
                json!({"operation": "plugin_list", "cursor": {"snapshot": snapshot, "offset": 4}})
            ),
            Ok(Operation::PluginList { cursor: Some(_) })
        ));
        for cursor in [
            Value::Null,
            json!([snapshot, 4]),
            json!({"offset": 4}),
            json!({"snapshot": snapshot, "offset": -1}),
            json!({"snapshot": snapshot, "offset": 4, "extra": false}),
        ] {
            assert!(parse(json!({"operation": "plugin_list", "cursor": cursor})).is_err());
        }
    }

    #[test]
    fn batch_selection_requires_every_required_permission_and_rejects_extra_items() {
        let directory =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/widget-js");
        let package = Package::read(&directory).unwrap();
        let mut manifest = package.manifest().clone();
        manifest.permissions.push(ekdys_core::Permission {
            capability: Capability::Status,
            scope: "self".into(),
            purpose: "Synthetic optional permission".into(),
            required: false,
        });
        use Capability::{Echo, Status, StorageRead};
        assert_eq!(validate_selection(&manifest, &[Echo]), Ok(()));
        assert_eq!(validate_selection(&manifest, &[Status, Echo]), Ok(()));
        assert_eq!(
            validate_selection(&manifest, &[Status]),
            Err("gui_required_permission_missing")
        );
        for selection in [[Echo, Echo], [Echo, StorageRead]] {
            assert_eq!(
                validate_selection(&manifest, &selection),
                Err("gui_consent_selection_invalid")
            );
        }
    }

    #[test]
    fn navigation_presentation_grants_only_the_internal_widget_ticket() {
        let manifest = r#"{"formatVersion":1,"name":"dev.test.navigation","version":"0.1.1","apiVersion":1,"target":"client","main":"plugin.js","permissions":[{"capability":"client.account.invoke","scope":"self","purpose":"Use the signed-in account","required":false}],"contributions":[{"type":"ui.navigation","label":"Workspace"},{"type":"ui.server-connection"}]}"#;
        let package =
            Package::from_parts(manifest, "globalThis.handle = () => null;".into()).unwrap();
        let mut runtime = Runtime::new(package, Path::new("unused"), 1, true).unwrap();
        let id = "dev.test.navigation";
        assert!(runtime.host.begin_call(id, Capability::Echo).is_err());
        assert_eq!(
            runtime.description()["permissions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(validate_selection(runtime.package.manifest(), &[Capability::Echo]).is_err());
        runtime
            .grant(&[], Instant::now() + WIDGET_LIFETIME)
            .unwrap();
        runtime.host.enable(id).unwrap();
        assert!(runtime.host.begin_call(id, Capability::Echo).is_ok());
        assert!(
            runtime
                .host
                .begin_call(id, Capability::AccountInvoke)
                .is_err()
        );
        assert!(
            runtime
                .host
                .begin_call(id, Capability::NotificationShow)
                .is_err()
        );
    }

    #[test]
    fn widget_expiry_is_authoritative_without_client_timers() {
        let directory =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/widget-js");
        let runtime = Runtime::new(
            Package::read(&directory).unwrap(),
            Path::new("unused-worker"),
            1,
            false,
        )
        .unwrap();
        let mut connection = Connection {
            windows: HashMap::new(),
            active: Some(runtime),
            worker: Path::new("unused-worker"),
            library: None,
            approvals: HashMap::new(),
            remembered: None::<std::convert::Infallible>,
            update: None,
        };
        let expired = Instant::now() - Duration::from_millis(1);
        connection.active.as_mut().unwrap().deadline = expired;
        assert_eq!(
            connection
                .perform(
                    Operation::Action(WidgetAction {
                        widget_id: 1,
                        revision: 1,
                        action: "increment".into(),
                        background: false,
                        value: None,
                        quote: None,
                        device: None,
                    }),
                    2
                )
                .unwrap_err()
                .code(),
            "gui_permission_expired"
        );
        assert!(connection.active.is_none());
        let open = || Operation::Open {
            directory: directory.to_string_lossy().into_owned(),
        };
        assert_eq!(connection.perform(open(), 3).unwrap()["widgetId"], 3);
        connection.active.as_mut().unwrap().deadline = expired;
        assert_eq!(
            connection
                .perform(
                    Operation::Consent(WidgetConsent {
                        widget_id: 3,
                        selected: Some(vec![Capability::Echo]),
                        remember: false,
                    }),
                    4,
                )
                .unwrap_err()
                .code(),
            "gui_permission_expired"
        );
        assert!(connection.active.is_none());
        assert_eq!(connection.perform(open(), 5).unwrap()["widgetId"], 5);
        assert_eq!(
            connection
                .perform(
                    Operation::Consent(WidgetConsent {
                        widget_id: 5,
                        selected: None,
                        remember: false,
                    }),
                    6
                )
                .unwrap()["status"],
            "declined"
        );
        assert!(connection.active.is_none());
    }

    #[test]
    fn requests_bind_exact_session_sequence_and_shape() {
        assert!(matches!(
            request(
                r#"{"session":"s","sequence":1,"operation":"open","directory":"/tmp/package"}"#,
                "s",
                1
            ),
            Ok((Operation::Open { .. }, false))
        ));
        for text in [
            r#"{"session":"other","sequence":1,"operation":"shutdown"}"#,
            r#"{"session":"s","sequence":2,"operation":"shutdown"}"#,
            r#"{"session":"s","sequence":1,"operation":"shutdown","allow":true}"#,
            r#"{"session":"s","sequence":1,"sequence":1,"operation":"shutdown"}"#,
            r#"{"session":"s","sequence":1,"operation":"action","widgetId":1,"revision":1,"action":"x","grant":true}"#,
            r#"{"session":"s","sequence":1,"operation":"consent","allow":true}"#,
        ] {
            assert!(request(text, "s", 1).is_err());
        }
    }
}
