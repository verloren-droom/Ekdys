// One bounded first-party application and one optional event consumer.
// The application owns its domain state; this module only commits public envelopes.

#[path = "data.rs"]
mod data;
#[path = "data_evaluation.rs"]
mod data_evaluation;
#[path = "evaluation.rs"]
mod evaluation;
#[path = "executions.rs"]
mod executions;
#[path = "extension.rs"]
mod extension;
#[path = "json_budget.rs"]
mod json_budget;
#[path = "management.rs"]
mod management;
#[cfg(feature = "media")]
#[path = "media.rs"]
mod media;
#[path = "packages.rs"]
mod packages;
#[path = "peers.rs"]
mod peers;
#[cfg(feature = "sqlcipher")]
#[path = "plugin_api.rs"]
mod plugin_api;
#[path = "protocol.rs"]
mod protocol;
#[path = "publication.rs"]
mod publication;
#[path = "request.rs"]
mod request;
#[cfg(feature = "sqlcipher")]
#[path = "selection.rs"]
mod selection;
#[cfg(feature = "sqlcipher")]
#[path = "storage.rs"]
mod storage;
#[path = "upload.rs"]
mod upload;

pub use data::{DataResult, DispatchResult, Outcome as DataOutcome, administration};
#[cfg(feature = "sqlcipher")]
pub use data_evaluation::AccountList;
pub use data_evaluation::{PendingData, PreparedData, PreparedDataDispatch};
pub use evaluation::{EvaluatedSelection, SelectionJob};
pub use executions::ExecutionMetrics;
pub use management::{ControlEffect, PluginStorageClear, Status};
pub const SERVER_GRANT_LIFETIME: Duration = Duration::from_secs(900);
pub use packages::PreparedPlugins;
pub use protocol::ParsedRequest;
pub use publication::PublicationResult;
pub use request::{REQUEST_TIMEOUT, RequestControl};
#[cfg(feature = "sqlcipher")]
pub use selection::{PendingSelection, PreparedSelectionDispatch, SelectionStep};
pub use upload::UploadResult;

use crate::{
    CallError as ServerError, Policy,
    limits::{MAX_APPLICATION_OUTPUT_BYTES, MAX_APPLICATION_STATE_BYTES},
    subjects::valid_subjects,
    timing::Timing,
};
use json_budget::fits_json_budget;
use protocol::{AppOutput, Input, identifier, text, validate_and_normalize_view};

use ekdys_core::{CallTicket, Capability, Consent, Host, parse_json};
use ekdys_executor::{Cancellation, CancellationSignal, ExecutionReport};
use ekdys_package::Package;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::Arc,
    thread::JoinHandle,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_INTEGER: u64 = 9_007_199_254_740_991;
const EXTENSION_CAPS: [Capability; 3] = [
    Capability::EventSubscribe,
    Capability::EventRead,
    Capability::AppInvoke,
];

/// Exact application permissions, shared by trusted management routing.
/// Availability of optional storage is checked separately during admission.
pub fn application_capability(capability: Capability) -> bool {
    matches!(
        capability,
        Capability::AppHandle
            | Capability::RecordRead
            | Capability::RecordWrite
            | Capability::StorageRead
            | Capability::StorageWrite
            | Capability::MediaDecode
    )
}
/// Synchronous execution boundary injected by trusted host assembly.
/// Authorization, output validation and state commit remain owned by Engine.
pub type Evaluation = dyn Fn(
        ekdys_core::PluginProgram<'_>,
        &str,
        &dyn CancellationSignal,
        &mut ExecutionReport,
    ) -> Result<String, ServerError>
    + Send
    + Sync;

/// Trusted assembly declares whether startup obtained fresh consent for the
/// reference event application and extension. Storage uses separate decisions.
/// Saved decisions never stand in for a current Host grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupAuthorization {
    Approved,
    AwaitingConsent,
    Locked,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HandlerInput<'a> {
    event_version: u8,
    state: &'a Value,
    event: &'a Value,
}

pub struct Commit {
    pub request_id: u64,
    pub revision: u64,
}
impl Commit {
    /// Same in-memory acknowledgement for every transport.
    pub fn receipt(&self) -> Value {
        json!({"version":1,"kind":"result","id":self.request_id,"status":"accepted","code":"memory_accepted","revision":self.revision})
    }
}

#[derive(Clone, Default, Serialize)]
pub struct Metrics {
    pub application_execution: Timing,
    pub application_last_error: Option<ServerError>,
    pub accepted: u64,
    pub rejected: u64,
    pub extension_dropped: u64,
    pub extension_failed: u64,
    pub extension_last_error: Option<ServerError>,
    pub extension_committed: u64,
    pub extension_queue_peak: usize,
    pub extension_inflight: usize,
}

struct Delivery {
    event: Value,
    tickets: [CallTicket; 3],
    app_ticket: CallTicket,
    revision: u64,
    input_revision: u64,
    deadline: Instant,
}

struct InFlight {
    delivery: Delivery,
    cancellation: Cancellation,
    thread: JoinHandle<(Result<Zeroizing<String>, ServerError>, ExecutionReport)>,
}

#[cfg(feature = "sqlcipher")]
pub struct FileTransferLimit {
    pub bytes: Option<u64>,
    // Keep the shared deployment lock until the authorized commit has finished.
    _guard: Option<std::fs::File>,
}

#[cfg(feature = "sqlcipher")]
impl FileTransferLimit {
    pub fn new(bytes: Option<u64>, guard: Option<std::fs::File>) -> Self {
        Self {
            bytes,
            _guard: guard,
        }
    }
    fn check(&self, length: usize) -> Result<(), &'static str> {
        if self.bytes.is_some_and(|limit| length as u64 > limit) {
            return Err("file_transfer_too_large");
        }
        Ok(())
    }
}
#[cfg(feature = "sqlcipher")]
type FileLimitReader = dyn Fn() -> Result<FileTransferLimit, &'static str> + Send;

#[cfg(feature = "sqlcipher")]
fn file_limit(reader: Option<&FileLimitReader>) -> Result<FileTransferLimit, &'static str> {
    match reader {
        Some(read) => read(),
        None => Ok(FileTransferLimit::new(
            Some(crate::limits::DEFAULT_FILE_TRANSFER_BYTES),
            None,
        )),
    }
}

pub struct Engine {
    #[cfg(feature = "sqlcipher")]
    file_limit_reader: Option<Box<FileLimitReader>>,
    host: Host,
    temporary: data::TemporaryRecords,
    #[cfg(feature = "sqlcipher")]
    storage: Option<ekdys_storage::Store>,
    #[cfg(feature = "sqlcipher")]
    storage_generation: u64,
    #[cfg(feature = "sqlcipher")]
    uploads: std::collections::BTreeMap<usize, upload::Upload>,
    app: Arc<Package>,
    extension: Option<Arc<Package>>,
    evaluate: Arc<Evaluation>,
    state: Value,
    view: Option<Value>,
    revision: u64,
    input_revision: u64,
    subject_ids: Box<[String]>,
    highest_request: Box<[u64]>,
    participant_request: u64,
    queue: VecDeque<Delivery>,
    inflight: Option<InFlight>,
    execution_failure: Option<&'static str>,
    metrics: Metrics,
    executions: ExecutionMetrics,
}

impl Engine {
    fn validate_startup_parameters(
        ttl: Duration,
        subjects: &[String],
    ) -> Result<(), ServerError> {
        if !valid_subjects(subjects.iter().map(String::as_str)) {
            return Err("invalid_subject".into());
        }
        if ttl.is_zero() || ttl > SERVER_GRANT_LIFETIME {
            return Err("invalid_lifetime".into());
        }
        Ok(())
    }

    /// Approved startup requires fresh approval of AppHandle and each allowed
    /// extension permission. Optional storage always needs a separate decision.
    /// Other startup states install packages without granting or executing them.
    /// Subjects come from the same checked bootstrap snapshot used by the transport.
    pub fn new(
        app: Package,
        extension: Option<Package>,
        ttl: Duration,
        evaluate: Arc<Evaluation>,
        subjects: impl Into<Vec<String>>,
        policy: impl Policy,
        startup_authorization: StartupAuthorization,
    ) -> Result<Self, ServerError> {
        let subjects = subjects.into();
        Self::validate_startup_parameters(ttl, &subjects)?;
        let prepared = PreparedPlugins::new(app, extension, policy)?;
        Self::start_prepared(prepared, ttl, evaluate, subjects, startup_authorization)
    }

    /// Consume the exact preflight snapshots and the Host that installed them.
    /// Current grants still require the trusted startup decision.
    pub fn from_prepared(
        prepared: PreparedPlugins,
        ttl: Duration,
        evaluate: Arc<Evaluation>,
        subjects: impl Into<Vec<String>>,
        startup_authorization: StartupAuthorization,
    ) -> Result<Self, ServerError> {
        let subjects = subjects.into();
        Self::validate_startup_parameters(ttl, &subjects)?;
        Self::start_prepared(prepared, ttl, evaluate, subjects, startup_authorization)
    }

    fn start_prepared(
        prepared: PreparedPlugins,
        ttl: Duration,
        evaluate: Arc<Evaluation>,
        subjects: Vec<String>,
        startup_authorization: StartupAuthorization,
    ) -> Result<Self, ServerError> {
        let PreparedPlugins {
            mut host,
            app,
            extension,
        } = prepared;
        if startup_authorization == StartupAuthorization::Locked {
            host.lock_authorization();
        }
        for prepared in std::iter::once(&app).chain(extension.iter()) {
            if startup_authorization != StartupAuthorization::Approved {
                continue;
            }
            let package = &prepared.package;
            let allowed = &prepared.allowed;
            for permission in &package.manifest().permissions {
                if !allowed.contains(&permission.capability) {
                    continue;
                }
                if package.manifest().name == app.package.manifest().name
                    && permission.capability != Capability::AppHandle
                {
                    continue;
                }
                host.decide(
                    &package.manifest().name,
                    permission.capability,
                    Consent::Allow,
                    ttl,
                )
                .map_err(|e| e.code())?;
            }
            if package
                .manifest()
                .permissions
                .iter()
                .all(|p| !p.required || allowed.contains(&p.capability))
                && let Err(error) = host.enable(&package.manifest().name)
            {
                // An optional extension remains installed when its required
                // provider is not ready; management and the app stay usable.
                if package.manifest().name == app.package.manifest().name
                    || !matches!(
                        error,
                        ekdys_core::HostError::DependencyMissing
                            | ekdys_core::HostError::DependencyUnavailable
                    )
                {
                    return Err(error.code().into());
                }
            }
        }
        let initialize = startup_authorization == StartupAuthorization::Approved
            && app.allowed.contains(&Capability::AppHandle);
        let mut engine = Self {
            #[cfg(feature = "sqlcipher")]
            file_limit_reader: None,
            host,
            temporary: data::TemporaryRecords::default(),
            #[cfg(feature = "sqlcipher")]
            storage: None,
            #[cfg(feature = "sqlcipher")]
            storage_generation: 0,
            #[cfg(feature = "sqlcipher")]
            uploads: Default::default(),
            app: Arc::new(app.package),
            extension: extension.map(|prepared| Arc::new(prepared.package)),
            evaluate,
            state: Value::Null,
            view: None,
            revision: 0,
            input_revision: 0,
            highest_request: vec![0; subjects.len()].into_boxed_slice(),
            subject_ids: subjects.into_boxed_slice(),
            participant_request: 0,
            queue: VecDeque::new(),
            inflight: None,
            execution_failure: None,
            metrics: Metrics::default(),
            executions: ExecutionMetrics::default(),
        };
        if initialize {
            engine.apply(Value::Null, None, None, None)?;
        }
        Ok(engine)
    }

    #[cfg(feature = "sqlcipher")]
    pub fn set_file_limit_reader(
        &mut self,
        read: impl Fn() -> Result<FileTransferLimit, &'static str> + Send + 'static,
    ) {
        self.file_limit_reader = Some(Box::new(read));
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Explicitly observe and reap accepted extension work within the caller's
    /// original lifetime. The existing one-flight owner remains responsible.
    pub fn settle_extensions(
        &mut self,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), &'static str> {
        while self.has_extension_work() {
            if cancelled() || Instant::now() >= deadline {
                self.shutdown_extension()?;
                return Err("extension_expired");
            }
            if let Some(result) = self.poll_extension() {
                result?;
            }
            if self.has_extension_work() {
                std::thread::park_timeout(
                    deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(1)),
                );
            }
        }
        Ok(())
    }
    /// Normal owners report teardown; Drop is an unwind fallback only.
    pub fn close(&mut self) -> Result<(), &'static str> {
        self.shutdown_extension()?;
        #[cfg(feature = "sqlcipher")]
        self.close_attached_storage()?;
        self.host.lock_authorization();
        self.clear_application();
        Ok(())
    }

    pub fn input_revision(&self) -> u64 {
        self.input_revision
    }

    /// Expose only the authenticated subject's finite request counter, so a new
    /// client can continue the sequence without replaying any uncertain operation.
    pub fn request_floor(&self, subject: &str) -> Result<u64, &'static str> {
        let index = self.subject_index(subject)?;
        Ok(self.highest_request[index])
    }

    pub fn subject_count(&self) -> usize {
        self.subject_ids.len()
    }

    /// Resolve an authenticated transport slot through the trusted startup mapping.
    pub fn subject_id(&self, slot: u8) -> Result<&str, &'static str> {
        slot.checked_sub(1)
            .and_then(|index| self.subject_ids.get(usize::from(index)))
            .map(String::as_str)
            .ok_or("invalid_subject")
    }

    fn subject_index(&self, subject: &str) -> Result<usize, &'static str> {
        self.subject_ids
            .iter()
            .position(|id| id == subject)
            .ok_or("invalid_subject")
    }

    pub fn metrics(&self) -> Metrics {
        let mut metrics = self.metrics.clone();
        metrics.extension_inflight = usize::from(self.inflight.is_some());
        metrics
    }

    /// Trusted management observation; independent of state and authorization.
    pub fn executions(&self) -> &ExecutionMetrics {
        &self.executions
    }

    /// A failed child reap is terminal for this assembly, even after its result
    /// has been consumed. Only the original executor owns that child; neither
    /// another call nor a new grant can establish that cleanup succeeded.
    pub fn execution_failure(&self) -> Option<&'static str> {
        self.execution_failure
    }

    fn observe_execution_failure(&mut self, error: Option<ServerError>) {
        if error.is_some_and(|error| error.code() == "worker_cleanup_failed")
            && self.execution_failure.is_none()
        {
            self.execution_failure = Some("worker_cleanup_failed");
            self.host.lock_authorization();
            self.clear_uploads();
            self.clear_application();
        }
    }

    /// Borrow the current declaration only while the engine cannot be mutated.
    /// Reading it still checks the application's current authorization.
    pub fn view(&self) -> Result<&Value, &'static str> {
        self.host
            .check_call(&self.app.manifest().name, Capability::AppHandle)
            .map_err(|e| e.code())?;
        self.view.as_ref().ok_or("application_unavailable")
    }

    /// Guard ordinary request tests without manufacturing an upload connection.
    #[cfg(test)]
    pub fn dispatch_connected(
        &mut self,
        subject: &str,
        raw: &str,
        control: &RequestControl<'_>,
    ) -> Result<DispatchResult, &'static str> {
        self.dispatch_guarded(subject, None, raw, Some(control))
    }

    /// The actor supplies its current authenticated connection generation.
    /// Uploads never infer that identity from a client-selected field.
    pub fn dispatch_connection(
        &mut self,
        subject: &str,
        connection: u64,
        raw: &str,
        control: &RequestControl<'_>,
    ) -> Result<DispatchResult, &'static str> {
        self.dispatch_guarded(subject, Some(connection), raw, Some(control))
    }

    /// Reuse the actor's strict parse without moving session authority with it.
    pub fn dispatch_parsed_connection(
        &mut self,
        subject: &str,
        connection: u64,
        parsed: ParsedRequest,
        control: &RequestControl<'_>,
    ) -> Result<DispatchResult, &'static str> {
        let result = (|| {
            Self::check_request(Some(control))?;
            let subject_index = self.subject_index(subject)?;
            self.dispatch_parsed_inner(
                subject,
                subject_index,
                Some(connection),
                parsed,
                Some(control),
            )
        })();
        self.record_dispatch_result(&result);
        result
    }

    fn dispatch_guarded(
        &mut self,
        subject: &str,
        connection: Option<u64>,
        raw: &str,
        control: Option<&RequestControl<'_>>,
    ) -> Result<DispatchResult, &'static str> {
        let result = self.dispatch_inner(subject, connection, raw, control);
        self.record_dispatch_result(&result);
        result
    }

    fn record_dispatch_result(&mut self, result: &Result<DispatchResult, &'static str>) {
        if result.is_err() || result.as_ref().is_ok_and(DispatchResult::is_failure) {
            self.metrics.rejected = self.metrics.rejected.saturating_add(1);
        }
    }

    fn dispatch_inner(
        &mut self,
        subject: &str,
        connection: Option<u64>,
        raw: &str,
        control: Option<&RequestControl<'_>>,
    ) -> Result<DispatchResult, &'static str> {
        Self::check_request(control)?;
        // The authenticated session determines the subject, never a client field.
        let subject_index = self.subject_index(subject)?;
        self.dispatch_parsed_inner(
            subject,
            subject_index,
            connection,
            ParsedRequest::parse(raw),
            control,
        )
    }

    fn dispatch_parsed_inner(
        &mut self,
        subject: &str,
        subject_index: usize,
        connection: Option<u64>,
        parsed: ParsedRequest,
        control: Option<&RequestControl<'_>>,
    ) -> Result<DispatchResult, &'static str> {
        let parsed = parsed.into_value()?;
        if parsed["kind"] == "upload" {
            return self
                .dispatch_upload(subject, subject_index, connection, parsed, control)
                .map(DispatchResult::Upload);
        }
        if parsed["kind"] == "event" {
            return self
                .dispatch_publication(subject, subject_index, parsed, control)
                .map(DispatchResult::Publication);
        }
        let input: Input = serde_json::from_value(parsed).map_err(|_| "invalid_input")?;
        if input.version != 1 || !matches!(input.kind.as_str(), "input" | "data") {
            return Err("invalid_input");
        }
        let previous = self.highest_request[subject_index];
        if input.id <= previous {
            if input.kind == "data" {
                return Ok(DispatchResult::Data(DataResult::failure(
                    input.id,
                    "request_repeated",
                )));
            }
            return Err("request_repeated");
        }
        // An observed request ID is spent even when its action is rejected. Never
        // turn an uncertain/rejected request into a second execution with the same ID.
        self.highest_request[subject_index] = input.id;
        if input.kind == "data" {
            return Ok(DispatchResult::Data(
                self.dispatch_data(subject, input, control),
            ));
        }
        let view = self.view()?;
        self.validate_input_revisions(view, input.revision, input.input_revision)?;
        Self::validate_public_input(view, &input.action, &input.value)?;
        let event = json!({"causation":null,"source":subject,"object":"main","kind":"input","action":input.action,"value":input.value,"depth":0});
        let commit = self
            .apply(event, Some((subject, input.id)), None, control)
            .map_err(ServerError::code)?;
        self.metrics.accepted = self.metrics.accepted.saturating_add(1);
        Ok(DispatchResult::Event(commit))
    }

    fn validate_input_revisions(
        &self,
        view: &Value,
        revision: u64,
        input_revision: u64,
    ) -> Result<(), &'static str> {
        if input_revision != self.input_revision
            || revision > self.revision
            || (view["inputBinding"] == "view" && revision != self.revision)
        {
            return Err("stale_revision");
        }
        Ok(())
    }

    fn validate_public_input(view: &Value, action: &str, value: &str) -> Result<(), &'static str> {
        let declared = view
            .get("input")
            .filter(|v| !v.is_null())
            .ok_or("input_unavailable")?;
        if declared["id"] != action {
            return Err("unknown_action");
        }
        let maximum = declared["maxBytes"].as_f64().ok_or("invalid_view")? as usize;
        if !text(value, maximum, false) {
            return Err("input_too_large_or_invalid");
        }
        Ok(())
    }

    fn apply(
        &mut self,
        event: Value,
        request: Option<(&str, u64)>,
        invocation_tickets: Option<&[CallTicket; 3]>,
        control: Option<&RequestControl<'_>>,
    ) -> Result<Commit, ServerError> {
        let result = self.apply_inner(event, request, invocation_tickets, control);
        if let Err(error) = &result {
            self.metrics.application_last_error = Some(*error);
        }
        result
    }

    fn apply_inner(
        &mut self,
        mut event: Value,
        request: Option<(&str, u64)>,
        invocation_tickets: Option<&[CallTicket; 3]>,
        control: Option<&RequestControl<'_>>,
    ) -> Result<Commit, ServerError> {
        let revision = self
            .revision
            .checked_add(1)
            .filter(|n| *n <= MAX_INTEGER)
            .ok_or("revision_exhausted")?;
        if !event.is_null() {
            event["id"] = Value::from(revision);
        }
        let ticket = self
            .host
            .begin_call(&self.app.manifest().name, Capability::AppHandle)
            .map_err(|e| e.code())?;
        let input = Zeroizing::new(
            serde_json::to_string(&HandlerInput {
                event_version: 1,
                state: &self.state,
                event: &event,
            })
            .expect("validated handler input must serialize"),
        );
        let raw = self.evaluate_application(&input, event.is_null(), request, control)?;
        drop(input);
        if raw.len() > MAX_APPLICATION_OUTPUT_BYTES {
            return Err("invalid_application_output".into());
        }
        let ekdys_core::JsonObject(mut output) =
            serde_json::from_value::<ekdys_core::JsonObject<AppOutput>>(
                parse_json(&raw).map_err(|_| "invalid_application_output")?,
            )
            .map_err(|_| "invalid_application_output")?;
        // The parsed candidate owns its values. Release the serialized copy
        // before further validation, final authorization or state publication.
        drop(raw);
        if output.event_version != 1
            || !fits_json_budget(&output.state, MAX_APPLICATION_STATE_BYTES)
            || output.events.len() > 1
        {
            return Err("invalid_application_output".into());
        }
        validate_and_normalize_view(&mut output.view)?;
        for emission in &output.events {
            if !identifier(&emission.topic) || !fits_json_budget(&emission.payload, 2_048) {
                return Err("invalid_application_output".into());
            }
        }
        self.host
            .finish_call(&self.app.manifest().name, ticket, Capability::AppHandle)
            .map_err(|e| e.code())?;
        if let Some(tickets) = invocation_tickets {
            self.check_delivery(tickets)?;
        }
        Self::check_request(control)?;
        if let Some(control) = control {
            control.check_commit()?;
        }
        // Only the application can opt into an input independent of its display.
        // A removed/recreated declaration or a restart always consumes a new token.
        if self.view.as_ref().is_none_or(|previous| {
            previous["inputBinding"] != output.view["inputBinding"]
                || previous["input"] != output.view["input"]
        }) {
            self.input_revision = revision;
        }
        self.state = output.state;
        self.view = Some(output.view);
        self.revision = revision;
        if !event.is_null() && event["depth"] == 0 {
            for emission in output.events {
                self.enqueue(&event, emission);
            }
        }
        Ok(Commit {
            request_id: request.map_or(0, |(_, id)| id),
            revision,
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Normal shutdown returns this result through the actor. Unwinding
        // still reclaims the owner without risking a second panic in Drop.
        let _ = self.shutdown_extension();
    }
}
