//! Actor owns application state, current connections and bounded publication.

use crate::{
    Command,
    authorization::policy::AuthorizationPolicy,
    engine::{ControlEffect, DispatchResult, Engine, PluginStorageClear, RequestControl},
    net::Metrics as NetworkMetrics,
    queue::{QueueMetrics, Receiver as QueueReceiver, Sender as QueueSender},
    timing::Timing,
};
use ekdys_core::{Capability, parse_json};
#[cfg(all(feature = "sqlcipher", unix))]
mod selection_evaluation;
#[cfg(all(feature = "sqlcipher", unix))]
use crate::engine::{ParsedRequest, PreparedSelectionDispatch};
use serde::Serialize;
use serde_json::{Value, json};
#[cfg(all(feature = "sqlcipher", unix))]
use std::collections::VecDeque;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

struct Client {
    #[cfg(test)]
    subject: u8,
    #[cfg(test)]
    network_metrics: NetworkMetrics,
    subject_id: String,
    connection: u64,
    outbound: QueueSender<Zeroizing<String>>,
    close: Arc<AtomicBool>,
    expires: Instant,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.close.store(true, Ordering::Release);
    }
}

struct ShutdownOnExit(Arc<AtomicBool>);

impl Drop for ShutdownOnExit {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

mod control;
pub use control::{CONTROL_REPLY_TIMEOUT, Control, ControlReply};
pub use control::{ControlSender, channel as control_channel};

const ACTIVE_CHECK: Duration = Duration::from_millis(5);
// A fallback for atomic-only shutdown/session observations, matching the
// network owner's existing maximum check window. Queue/control wakes return
// immediately; this is never a minimum delay or a request latency budget.
const IDLE_CHECK: Duration = Duration::from_millis(25);

/// Only trusted management constructs approvals or independently verified policy updates.
pub enum ControlAction {
    Command(String),
    #[cfg(all(feature = "sqlcipher", unix))]
    Participant {
        account: String,
        application: String,
        action: String,
        value: Zeroizing<String>,
    },
    ApproveApplication(Capability),
    RevokeApplication(Capability),
    ApproveExtension(Capability),
    ApplyAuthorization(AuthorizationPolicy),
    #[cfg(all(feature = "sqlcipher", unix))]
    CreateStorage {
        path: std::path::PathBuf,
        context: ekdys_storage::Context,
        key: ekdys_storage::DataKey,
    },
    #[cfg(all(feature = "sqlcipher", unix))]
    OpenStorage {
        path: std::path::PathBuf,
        context: ekdys_storage::Context,
        key: ekdys_storage::DataKey,
    },
    #[cfg(all(feature = "sqlcipher", unix))]
    UnlockStorage(ekdys_storage::DataKey),
    #[cfg(all(feature = "sqlcipher", unix))]
    CopyStorage {
        path: std::path::PathBuf,
        key: ekdys_storage::DataKey,
    },
    #[cfg(all(feature = "sqlcipher", unix))]
    BackupStorage {
        path: std::path::PathBuf,
        key: ekdys_storage::DataKey,
    },
    #[cfg(all(feature = "sqlcipher", unix))]
    HandoffStorage {
        path: std::path::PathBuf,
        key: ekdys_storage::DataKey,
    },
}

#[derive(Default, Serialize)]
struct Pipeline {
    input_dequeued: u64,
    input_stale: u64,
    session_closed: u64,
    #[cfg(all(feature = "sqlcipher", unix))]
    selection_inflight_peak: usize,
    dispatch: Timing,
    fanout: Timing,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum ViewMessage<'a> {
    #[serde(rename_all = "camelCase")]
    Snapshot {
        version: u8,
        revision: u64,
        input_revision: u64,
        request_floor: u64,
        view: &'a Value,
    },
    Unavailable {
        version: u8,
        code: &'static str,
    },
}

fn send(client: &Client, message: &impl Serialize) {
    // Serialize the borrowed declaration straight into the owned queue payload.
    // All fields are validated JSON values, strings or finite host counters.
    let text = Zeroizing::new(
        serde_json::to_string(message).expect("validated outbound frame must serialize"),
    );
    #[cfg(test)]
    if let Some(id) = client.network_metrics.trace().request_id(&text) {
        client.network_metrics.trace().record(
            client.subject,
            client.connection,
            id,
            crate::net::trace::Stage::OutboundReady,
            Instant::now(),
            None,
        );
    }
    if client.outbound.try_send(text).is_err() {
        client.close.store(true, Ordering::Release);
    }
}

fn reply_backpressured(client: Option<&Client>, connection: u64, deadline: Instant) -> bool {
    let Some(client) = client
        .filter(|client| client.connection == connection && !client.close.load(Ordering::Acquire))
    else {
        return false;
    };
    // One response plus a possible snapshot is the maximum targeted output.
    // Only this actor produces these frames; a consumer can only free slots.
    let required = ekdys_peer::account::management::RuntimePolicy::MIN_OUTBOUND_QUEUE as usize;
    match client.outbound.wait_for_capacity(required, Duration::ZERO) {
        Ok(()) => false,
        Err(mpsc::TrySendError::Disconnected(())) => {
            client.close.store(true, Ordering::Release);
            false
        }
        Err(mpsc::TrySendError::Full(())) => {
            let remaining = deadline
                .min(client.expires)
                .saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                client.close.store(true, Ordering::Release);
                return false;
            }
            let _ = client
                .outbound
                .wait_for_capacity(required, remaining.min(ACTIVE_CHECK));
            // Always return to the actor's management and cancellation checks
            // after a wait. Neither its one blocked command nor its deadline changes.
            true
        }
    }
}

fn command_backpressured(command: &Command, clients: &BTreeMap<u8, Client>) -> bool {
    match command {
        Command::Input {
            subject,
            connection,
            deadline,
            ..
        } => reply_backpressured(clients.get(subject), *connection, *deadline),
        _ => false,
    }
}
fn snapshot<'a>(
    engine: &'a Engine,
    subject: u8,
    view: Result<&'a Value, &'static str>,
) -> ViewMessage<'a> {
    let floor = engine
        .subject_id(subject)
        .and_then(|id| engine.request_floor(id));
    match (view, floor) {
        (Ok(view), Ok(floor)) => ViewMessage::Snapshot {
            version: 1,
            revision: engine.revision(),
            input_revision: engine.input_revision(),
            request_floor: floor,
            view,
        },
        (Err(code), _) | (_, Err(code)) => ViewMessage::Unavailable { version: 1, code },
    }
}
fn broadcast_snapshot(
    engine: &Engine,
    clients: &BTreeMap<u8, Client>,
    timing: &mut Timing,
    started: Instant,
    view: Result<&Value, &'static str>,
) -> bool {
    let unavailable = view.is_err();
    for (subject, client) in clients {
        send(client, &snapshot(engine, *subject, view));
    }
    timing.record(started.elapsed());
    unavailable
}

fn request_id(raw: &str) -> u64 {
    parse_json(raw)
        .ok()
        .and_then(|value| value.get("id").and_then(Value::as_f64))
        .filter(|id| {
            id.is_finite() && id.fract() == 0.0 && (1.0..=9_007_199_254_740_991.0).contains(id)
        })
        .map_or(0, |id| id as u64)
}

#[cfg(all(feature = "sqlcipher", unix))]
struct QueuedCommand {
    command: Command,
    parsed: Option<ParsedRequest>,
    parse_elapsed: Duration,
}

#[cfg(all(feature = "sqlcipher", unix))]
impl QueuedCommand {
    fn new(command: Command, _network_metrics: &NetworkMetrics) -> Self {
        #[cfg(test)]
        let work = _network_metrics.trace().start_work();
        let started = Instant::now();
        let parsed = match &command {
            Command::Input { text, .. } => Some(ParsedRequest::parse(text)),
            _ => None,
        };
        let parse_elapsed = started.elapsed();
        #[cfg(test)]
        if let Command::Input {
            subject,
            connection,
            text,
            ..
        } = &command
            && let Some(id) = _network_metrics.trace().request_id(text)
        {
            _network_metrics
                .trace()
                .finish_work(*subject, *connection, id, "parse", work);
        }
        Self {
            command,
            parsed,
            parse_elapsed,
        }
    }
}

#[cfg(all(feature = "sqlcipher", unix))]
struct FinishedSelection {
    cleanup_error: Option<&'static str>,
    continuation: Option<(crate::engine::PendingSelection, crate::engine::SelectionJob)>,
}

#[cfg(all(feature = "sqlcipher", unix))]
fn finish_selection_flight(
    flight: &mut selection_evaluation::Flight,
    engine: &mut Engine,
    clients: &BTreeMap<u8, Client>,
    shutdown: &AtomicBool,
    pipeline: &mut Pipeline,
    network_metrics: &NetworkMetrics,
) -> FinishedSelection {
    use crate::engine::SelectionStep;

    let subject = flight.subject;
    let connection = flight.connection;
    let closed = Arc::clone(&flight.closed);
    let expires = flight.expires;
    let deadline = flight.deadline;
    let started = flight.started;
    let cancellation = flight.cancellation();
    let id = flight.request_id();
    #[cfg(test)]
    let executions_before = engine.executions().observed_count();
    let (pending, evaluated) = flight.finish();
    let cleanup_error = evaluated
        .as_ref()
        .and_then(crate::engine::EvaluatedSelection::cleanup_error);
    let current = || crate::check_current(deadline);
    let control = RequestControl::new(&closed, expires, shutdown, deadline)
        .observe_cancellation(&cancellation)
        .with_commit(&current);
    #[cfg(test)]
    let work = network_metrics.trace().start_work();
    let result = engine.advance_prepared_selection(pending, evaluated, Some(&control));
    #[cfg(test)]
    network_metrics.trace().finish_work(
        subject,
        connection,
        id,
        if matches!(&result, Ok(SelectionStep::Evaluation { .. })) {
            "transform_prepare"
        } else {
            "finish"
        },
        work,
    );
    let result = match result {
        Ok(SelectionStep::Evaluation { pending, job }) => {
            return FinishedSelection {
                cleanup_error,
                continuation: Some((pending, job)),
            };
        }
        Ok(SelectionStep::Complete(result)) => Ok(result),
        Err(code) => Err(code),
    };
    pipeline.dispatch.record(started.elapsed());
    #[cfg(test)]
    network_metrics.trace().record(
        subject,
        connection,
        id,
        crate::net::trace::Stage::DispatchFinished,
        Instant::now(),
        engine.executions().report_since(executions_before),
    );
    #[cfg(not(test))]
    let _ = network_metrics;
    if matches!(&result, Err("session_closed")) {
        pipeline.session_closed = pipeline.session_closed.saturating_add(1);
    }
    if let Some(client) = clients
        .get(&subject)
        .filter(|client| client.connection == connection && !client.close.load(Ordering::Acquire))
    {
        match result {
            Ok(DispatchResult::Data(result)) => send(client, &result),
            Ok(DispatchResult::Publication(result)) => send(client, &result),
            Ok(DispatchResult::Upload(result)) => send(client, &result),
            Err(code) => {
                send(
                    client,
                    &json!({"version":1,"kind":"result","id":id,"status":"rejected","code":code,"revision":engine.revision()}),
                );
                send(client, &snapshot(engine, subject, engine.view()));
            }
            Ok(DispatchResult::Event(_)) => {
                unreachable!("selection cannot change application state")
            }
        }
    }
    FinishedSelection {
        cleanup_error,
        continuation: None,
    }
}

/// The actor owns the application and its optional, single-use media listener.
/// Management messages contain intent only, so rejected or stale commands
/// cannot abandon a directory owner inside the control queue.
pub struct Application {
    pub engine: Engine,
    #[cfg(all(feature = "sqlcipher", unix))]
    pub selection_workers: std::num::NonZeroU32,
    #[cfg(all(feature = "sqlcipher", unix))]
    pub accounts: Option<crate::accounts::users::ApplicationAccounts>,
    #[cfg(feature = "media")]
    pub media: Option<crate::accounts::users::PluginMediaEndpoint>,
}
impl From<Engine> for Application {
    fn from(engine: Engine) -> Self {
        Self {
            engine,
            #[cfg(all(feature = "sqlcipher", unix))]
            selection_workers: crate::net::RuntimeLimits::default().selection_workers,
            #[cfg(all(feature = "sqlcipher", unix))]
            accounts: None,
            #[cfg(feature = "media")]
            media: None,
        }
    }
}

pub fn run(
    // Keep Engine in the first parameter's drop scope: on unwind the later
    // queue parameters must close before Engine waits for extension cleanup.
    Application {
        mut engine,
        #[cfg(all(feature = "sqlcipher", unix))]
        selection_workers,
        #[cfg(all(feature = "sqlcipher", unix))]
        accounts,
        #[cfg(feature = "media")]
        mut media,
    }: Application,
    input: QueueReceiver<Command>,
    control: Receiver<Control>,
    shutdown: Arc<AtomicBool>,
    actor_metrics: QueueMetrics,
    outbound_metrics: QueueMetrics,
    network_metrics: NetworkMetrics,
) -> Result<(), &'static str> {
    let _shutdown = ShutdownOnExit(shutdown.clone());
    #[cfg(all(feature = "sqlcipher", unix))]
    if let Some(owner) = &accounts {
        engine.set_file_limit_reader(owner.transfer_reader()?);
    }
    let mut clients: BTreeMap<u8, Client> = BTreeMap::new();
    let mut pipeline = Pipeline::default();
    let mut expiry_check = Instant::now();
    #[cfg(all(feature = "sqlcipher", unix))]
    let mut calculations =
        selection_evaluation::Calculations::new(selection_workers, engine.subject_count());
    #[cfg(all(feature = "sqlcipher", unix))]
    let mut selection_flights: VecDeque<selection_evaluation::Flight> = VecDeque::new();
    #[cfg(all(feature = "sqlcipher", unix))]
    // At most one bounded parsed input accompanies the existing blocked owner.
    let mut blocked: Option<QueuedCommand> = None;
    #[cfg(not(all(feature = "sqlcipher", unix)))]
    let mut blocked: Option<Command> = None;
    #[cfg(all(feature = "sqlcipher", unix))]
    let mut selection_failure: Option<&'static str> = None;
    // This observation deduplicates notifications; Engine owns authorization.
    let mut last_broadcast_unavailable = false;
    'actor: while !shutdown.load(Ordering::Acquire) {
        if engine.execution_failure().is_some() {
            break;
        }
        engine.prune_uploads();
        clients.retain(|subject, c| {
            if Instant::now() >= c.expires {
                c.close.store(true, Ordering::Release);
            }
            let keep = !c.close.load(Ordering::Acquire);
            if !keep {
                engine.discard_connection_upload(*subject, c.connection);
            }
            keep
        });
        // Control has its own bounded queue; revocation is not hidden behind input backlog.
        while let Ok(control) = control.try_recv() {
            if shutdown.load(Ordering::Acquire) || engine.execution_failure().is_some() {
                break 'actor;
            }
            // Reject stale intent before cancelling active work or mutating Engine.
            if let Err(code) = control.operation.check_current() {
                let _ = control.reply.try_send(format!("control_rejected {code}"));
                continue;
            }
            let (response, view_changed) = match control.action {
                ControlAction::Command(command) if command == "metrics" => {
                    let mut metrics = json!(engine.metrics());
                    metrics["actor_queue"] = json!(actor_metrics.snapshot());
                    metrics["outbound_queue"] = json!(outbound_metrics.snapshot());
                    metrics["network"] = json!(network_metrics.snapshot());
                    metrics["pipeline"] = json!(pipeline);
                    (metrics.to_string(), false)
                }
                ControlAction::Command(command) if command == "status" => (
                    match engine.status() {
                        Ok(status) => json!(status).to_string(),
                        Err(code) => format!("control_rejected {code}"),
                    },
                    false,
                ),
                ControlAction::Command(command)
                    if matches!(command.as_str(), "review app" | "review extension") =>
                {
                    (
                        match engine.plugin_review(command == "review extension") {
                            Ok(review) => review.to_string(),
                            Err(code) => format!("control_rejected {code}"),
                        },
                        false,
                    )
                }
                ControlAction::Command(command) if command.starts_with("plugin-storage ") => {
                    let response = (|| {
                        let mut parts = command.split(' ').skip(1);
                        let (Some(role @ ("app" | "extension")), Some(digest)) =
                            (parts.next(), parts.next())
                        else {
                            return Err("unknown_control");
                        };
                        let clear = match (parts.next(), parts.next(), parts.next()) {
                            (Some("inspect"), None, None) => None,
                            (Some("clear-cache"), None, None) => Some(PluginStorageClear::Cache),
                            (Some("delete-data"), Some(revision), None) => {
                                Some(PluginStorageClear::Data(
                                    revision.parse().map_err(|_| "unknown_control")?,
                                ))
                            }
                            _ => return Err("unknown_control"),
                        };
                        engine.plugin_storage(role == "extension", digest, clear, &|| {
                            if shutdown.load(Ordering::Acquire) {
                                return Err("control_cancelled");
                            }
                            control.operation.check_current()
                        })
                    })();
                    (
                        response.map_or_else(
                            |code| format!("control_rejected {code}"),
                            |value| value.to_string(),
                        ),
                        false,
                    )
                }
                ControlAction::Command(command) if command == "executions" => (
                    serde_json::to_string(engine.executions())
                        .expect("numeric execution observations must serialize"),
                    false,
                ),
                #[cfg(all(feature = "sqlcipher", unix))]
                ControlAction::Participant {
                    ref account,
                    ref application,
                    ref action,
                    ref value,
                } => {
                    let closed = AtomicBool::new(false);
                    let request = RequestControl::new(
                        &closed,
                        control.operation.deadline,
                        &shutdown,
                        control.operation.deadline,
                    );
                    let current = || control.operation.check_current();
                    let response = engine
                        .dispatch_authenticated_account_input(
                            account,
                            application,
                            action,
                            value,
                            &request.with_commit(&current),
                        )
                        .and_then(|mut result| {
                            if let Some(accounts) = &accounts {
                                result.project_reply(|value| {
                                    // Directory verification performs its own TLS I/O.
                                    // Keep cancellation checks cheap during that I/O.
                                    if accounts.project_profiles(value, account, &|| {
                                        if shutdown.load(Ordering::Acquire) {
                                            return Err("control_cancelled");
                                        }
                                        control.operation.check()
                                    })? {
                                        current()?;
                                    }
                                    Ok(())
                                });
                            }
                            serde_json::to_string(&result).map_err(|_| "management_output_invalid")
                        });
                    (
                        response.unwrap_or_else(|code| format!("control_rejected {code}")),
                        false,
                    )
                }
                #[cfg(all(feature = "sqlcipher", unix))]
                ControlAction::Command(ref command) if command.starts_with("plugin-admin ") => {
                    let response = (|| {
                        let (operator, body) = command
                            .strip_prefix("plugin-admin ")
                            .and_then(|body| body.split_once(' '))
                            .ok_or("management_plugin_command_invalid")?;
                        let closed = AtomicBool::new(false);
                        let request = RequestControl::new(
                            &closed,
                            control.operation.deadline,
                            &shutdown,
                            control.operation.deadline,
                        );
                        let current = || control.operation.check_current();
                        let (plugin, value) = body
                            .split_once(' ')
                            .ok_or("management_plugin_command_invalid")?;
                        let read = || {
                            let directory =
                                accounts.as_ref().ok_or("user_directory_unavailable")?;
                            directory.enabled(&|| {
                                if shutdown.load(Ordering::Acquire) {
                                    return Err("control_cancelled");
                                }
                                control.operation.check()
                            })
                        };
                        let result = engine.manage_plugin(
                            plugin,
                            (operator != "-").then_some(operator),
                            accounts
                                .as_ref()
                                .filter(|accounts| accounts.registered_accounts())
                                .map(|_| &read as &crate::engine::AccountList<'_>),
                            value.to_owned(),
                            &request.with_commit(&current),
                        )?;
                        serde_json::to_string(&result).map_err(|_| "management_output_invalid")
                    })();
                    (
                        response.unwrap_or_else(|code| format!("control_rejected {code}")),
                        false,
                    )
                }
                action => {
                    #[cfg(all(feature = "sqlcipher", unix))]
                    for flight in &selection_flights {
                        flight.cancel();
                    }
                    let success_response = String::new();
                    #[cfg(all(feature = "sqlcipher", unix))]
                    let mut success_response = success_response;
                    let (result, view_changed) = match action {
                        #[cfg(feature = "media")]
                        ControlAction::Command(command) if command == "preview media" => {
                            let cancelled = || control.operation.should_stop(&shutdown);
                            (
                                media.take().ok_or("media_listener_unavailable").and_then(
                                    |endpoint| {
                                        endpoint.serve(
                                            &mut engine,
                                            control.operation.deadline,
                                            &cancelled,
                                        )
                                    },
                                ),
                                false,
                            )
                        }
                        ControlAction::Command(command) => match engine.control_checked(
                            &command,
                            Some(
                                &RequestControl::new(
                                    &AtomicBool::new(false),
                                    control.operation.deadline,
                                    &shutdown,
                                    control.operation.deadline,
                                )
                                .with_commit(&|| control.operation.check_current()),
                            ),
                        ) {
                            Ok(effect) => (Ok(()), effect == ControlEffect::ApplicationChanged),
                            Err(code) => (Err(code), false),
                        },
                        #[cfg(all(feature = "sqlcipher", unix))]
                        ControlAction::Participant { .. } => {
                            unreachable!("handled as application input")
                        }
                        ControlAction::ApproveApplication(capability) => (
                            engine.approve_application(capability),
                            capability == Capability::AppHandle,
                        ),
                        ControlAction::RevokeApplication(capability) => {
                            match engine.revoke_application(capability) {
                                Ok(effect) => (Ok(()), effect == ControlEffect::ApplicationChanged),
                                Err(code) => (Err(code), false),
                            }
                        }
                        ControlAction::ApproveExtension(capability) => {
                            (engine.approve_extension(capability), false)
                        }
                        ControlAction::ApplyAuthorization(policy) => {
                            match engine.apply_authorization(policy) {
                                Ok(effect) => (Ok(()), effect == ControlEffect::ApplicationChanged),
                                Err(code) => (Err(code), false),
                            }
                        }
                        #[cfg(all(feature = "sqlcipher", unix))]
                        ControlAction::CreateStorage { path, context, key } => {
                            (engine.create_storage(&path, key, context), false)
                        }
                        #[cfg(all(feature = "sqlcipher", unix))]
                        ControlAction::OpenStorage { path, context, key } => {
                            (engine.open_storage(&path, key, context), false)
                        }
                        #[cfg(all(feature = "sqlcipher", unix))]
                        ControlAction::UnlockStorage(key) => (engine.unlock_storage(key), false),
                        #[cfg(all(feature = "sqlcipher", unix))]
                        ControlAction::CopyStorage { path, key } => {
                            let cancelled = || control.operation.should_stop(&shutdown);
                            (engine.copy_storage(&path, key, &cancelled), false)
                        }
                        #[cfg(all(feature = "sqlcipher", unix))]
                        ControlAction::BackupStorage { path, key } => {
                            let cancelled = || control.operation.should_stop(&shutdown);
                            let result =
                                engine
                                    .backup_storage(&path, key, &cancelled)
                                    .map(|receipt| {
                                        success_response = format!(
                                            "storage_backup_ready {} {}",
                                            crate::encoding::encode_hex(receipt.ciphertext_hash()),
                                            receipt.bytes(),
                                        );
                                    });
                            (result, false)
                        }
                        #[cfg(all(feature = "sqlcipher", unix))]
                        ControlAction::HandoffStorage { path, key } => {
                            let cancelled = || control.operation.should_stop(&shutdown);
                            (engine.handoff_storage(&path, key, &cancelled), false)
                        }
                    };
                    match result {
                        Ok(()) if success_response.is_empty() => {
                            ("control_ok".into(), view_changed)
                        }
                        Ok(()) => (success_response, view_changed),
                        Err(code) => (format!("control_rejected {code}"), false),
                    }
                }
            };
            let response = match control.operation.check_current() {
                Ok(()) => response,
                Err(_) => "control_unknown current_unavailable".into(),
            };
            let _ = control.reply.try_send(response);
            if view_changed {
                last_broadcast_unavailable = broadcast_snapshot(
                    &engine,
                    &clients,
                    &mut pipeline.fanout,
                    Instant::now(),
                    engine.view(),
                );
            }
        }
        #[cfg(all(feature = "sqlcipher", unix))]
        {
            for flight in &selection_flights {
                if flight.closed.load(Ordering::Acquire)
                    || Instant::now() >= flight.expires
                    || Instant::now() >= flight.deadline
                    || !clients.get(&flight.subject).is_some_and(|client| {
                        client.connection == flight.connection
                            && !client.close.load(Ordering::Acquire)
                    })
                {
                    flight.cancel();
                }
            }
            // Preserve selection/Store admission order. Only pure evaluator work
            // overlaps; no second thread can read or mutate Engine or Store.
            while selection_flights
                .front_mut()
                .is_some_and(|flight| flight.is_finished())
            {
                let front = selection_flights.front().expect("finished selection owner");
                if reply_backpressured(
                    clients.get(&front.subject),
                    front.connection,
                    front.deadline,
                ) {
                    break;
                }
                let mut flight = selection_flights
                    .pop_front()
                    .expect("finished selection owner");
                let finished = finish_selection_flight(
                    &mut flight,
                    &mut engine,
                    &clients,
                    &shutdown,
                    &mut pipeline,
                    &network_metrics,
                );
                if let Some(error) = finished.cleanup_error {
                    selection_failure.get_or_insert(error);
                    shutdown.store(true, Ordering::Release);
                }
                if let Some((pending, job)) = finished.continuation {
                    flight.submit(pending, Some(job), input.wake_handle(), &mut calculations);
                    selection_flights.push_front(flight);
                    break;
                }
            }
        }
        // A synchronous stage may outlive the request to stop. Admit no next
        // stage after observing it; the common exit path retains every owner.
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        #[cfg(all(feature = "sqlcipher", unix))]
        let may_poll_extension = selection_flights.is_empty();
        #[cfg(not(all(feature = "sqlcipher", unix)))]
        let may_poll_extension = true;
        if may_poll_extension
            && let Some(Ok(_)) = engine.poll_extension_checked(&crate::check_current)
        {
            last_broadcast_unavailable = broadcast_snapshot(
                &engine,
                &clients,
                &mut pipeline.fanout,
                Instant::now(),
                engine.view(),
            );
        }
        if engine.execution_failure().is_some() {
            break;
        }
        // Failed extension work is retained in trusted engine metrics;
        // it does not change the application's view or accepted results.
        if expiry_check.elapsed() >= Duration::from_secs(1) {
            let started = Instant::now();
            let view = engine.view();
            if view.is_err() && !last_broadcast_unavailable {
                last_broadcast_unavailable =
                    broadcast_snapshot(&engine, &clients, &mut pipeline.fanout, started, view);
            }
            expiry_check = Instant::now();
        }
        let active = engine.has_extension_work();
        #[cfg(all(feature = "sqlcipher", unix))]
        let active = active || !selection_flights.is_empty();
        let input_wait = if active { ACTIVE_CHECK } else { IDLE_CHECK };
        #[cfg(all(feature = "sqlcipher", unix))]
        let (command, parsed, parse_elapsed) = {
            let candidate = blocked.take().map(Ok).unwrap_or_else(|| {
                input
                    .recv_timeout(input_wait)
                    .map(|command| QueuedCommand::new(command, &network_metrics))
            });
            if let Ok(queued) = candidate {
                if command_backpressured(&queued.command, &clients) {
                    blocked = Some(queued);
                    continue;
                }
                let defer = match &queued.command {
                    Command::Input {
                        subject,
                        connection,
                        ..
                    } if !selection_flights.is_empty() => {
                        selection_flights.len() >= calculations.limit()
                            || selection_flights
                                .iter()
                                .any(|flight| flight.subject == *subject)
                            || !clients.get(subject).is_some_and(|client| {
                                queued.parsed.as_ref().is_some_and(|parsed| {
                                    parsed.may_prepare_selection(
                                        &engine,
                                        &client.subject_id,
                                        *connection,
                                    )
                                })
                            })
                    }
                    #[cfg(unix)]
                    Command::AccountData(_) => !selection_flights.is_empty(),
                    _ => false,
                };
                if defer {
                    blocked = Some(queued);
                    input.wait_for_wake(ACTIVE_CHECK);
                    continue;
                }
                (Ok(queued.command), queued.parsed, queued.parse_elapsed)
            } else {
                (candidate.map(|queued| queued.command), None, Duration::ZERO)
            }
        };
        #[cfg(not(all(feature = "sqlcipher", unix)))]
        let command = {
            let candidate = blocked
                .take()
                .map(Ok)
                .unwrap_or_else(|| input.recv_timeout(input_wait));
            if let Ok(command) = candidate {
                if command_backpressured(&command, &clients) {
                    blocked = Some(command);
                    continue;
                }
                Ok(command)
            } else {
                candidate
            }
        };
        #[cfg(test)]
        let dequeued = Instant::now();
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        match command {
            #[cfg(unix)]
            Ok(Command::AccountData(request)) => request.dispatch(&mut engine, &shutdown),
            Ok(Command::Connect {
                subject,
                connection,
                outbound,
                close,
                expires,
            }) => {
                let Ok(subject_id) = engine.subject_id(subject) else {
                    close.store(true, Ordering::Release);
                    continue;
                };
                if close.load(Ordering::Acquire)
                    || Instant::now() >= expires
                    || clients
                        .get(&subject)
                        .is_some_and(|c| c.connection >= connection)
                {
                    close.store(true, Ordering::Release);
                    continue;
                }
                if let Some(previous) = clients.insert(
                    subject,
                    Client {
                        #[cfg(test)]
                        subject,
                        #[cfg(test)]
                        network_metrics: network_metrics.clone(),
                        subject_id: subject_id.to_owned(),
                        connection,
                        outbound,
                        close,
                        expires,
                    },
                ) {
                    engine.discard_connection_upload(subject, previous.connection);
                }
                send(
                    &clients[&subject],
                    &snapshot(&engine, subject, engine.view()),
                );
            }
            Ok(Command::Input {
                subject,
                connection,
                text,
                deadline,
            }) => {
                pipeline.input_dequeued = pipeline.input_dequeued.saturating_add(1);
                let Some(client) = clients
                    .get(&subject)
                    .filter(|c| c.connection == connection && !c.close.load(Ordering::Acquire))
                else {
                    pipeline.input_stale = pipeline.input_stale.saturating_add(1);
                    continue;
                };
                #[cfg(test)]
                let trace_id = network_metrics.trace().request_id(&text);
                #[cfg(test)]
                let executions_before = engine.executions().observed_count();
                #[cfg(test)]
                if let Some(id) = trace_id {
                    network_metrics.trace().record(
                        subject,
                        connection,
                        id,
                        crate::net::trace::Stage::ActorStarted,
                        dequeued,
                        None,
                    );
                }
                let started = Instant::now();
                // Include the one earlier parse, but exclude blocked-slot waiting.
                #[cfg(all(feature = "sqlcipher", unix))]
                let started = started.checked_sub(parse_elapsed).unwrap_or(started);
                #[cfg(all(test, feature = "sqlcipher", unix))]
                let work = network_metrics.trace().start_work();
                #[cfg(all(feature = "sqlcipher", unix))]
                let prepared = engine.prepare_selection_parsed(
                    &client.subject_id,
                    connection,
                    parsed.expect("input owns one strict parse"),
                    &RequestControl::new(&client.close, client.expires, &shutdown, deadline)
                        .with_commit(&|| crate::check_current(deadline)),
                    selection_flights.is_empty(),
                );
                #[cfg(all(test, feature = "sqlcipher", unix))]
                if let Some(id) = trace_id {
                    network_metrics
                        .trace()
                        .finish_work(subject, connection, id, "prepare", work);
                }
                #[cfg(all(feature = "sqlcipher", unix))]
                let prepared =
                    prepared.unwrap_or_else(|code| PreparedSelectionDispatch::Selection {
                        pending: crate::engine::PendingSelection::Rejected {
                            id: request_id(&text),
                            code,
                        },
                        job: None,
                    });
                #[cfg(all(feature = "sqlcipher", unix))]
                let result = match prepared {
                    // With no earlier owner, a result requiring no calculation
                    // can finish directly without allocating a task or stop flag.
                    PreparedSelectionDispatch::Selection { pending, job: None }
                        if selection_flights.is_empty() =>
                    {
                        #[cfg(test)]
                        let work = network_metrics.trace().start_work();
                        let result = engine.advance_prepared_selection(
                            pending,
                            None,
                            Some(
                                &RequestControl::new(
                                    &client.close,
                                    client.expires,
                                    &shutdown,
                                    deadline,
                                )
                                .with_commit(&|| crate::check_current(deadline)),
                            ),
                        );
                        let result = result.map(|step| match step {
                            crate::engine::SelectionStep::Complete(result) => result,
                            crate::engine::SelectionStep::Evaluation { .. } => {
                                unreachable!("an unevaluated selection cannot continue")
                            }
                        });
                        #[cfg(test)]
                        if let Some(id) = trace_id {
                            network_metrics
                                .trace()
                                .finish_work(subject, connection, id, "finish", work);
                        }
                        result
                    }
                    PreparedSelectionDispatch::Selection { pending, job } => {
                        let request = selection_evaluation::Request {
                            subject,
                            connection,
                            started,
                            closed: Arc::clone(&client.close),
                            expires: client.expires,
                            deadline,
                            shutdown: Arc::clone(&shutdown),
                        };
                        let flight = selection_evaluation::Flight::start(
                            request,
                            pending,
                            job,
                            input.wake_handle(),
                            &mut calculations,
                        );
                        selection_flights.push_back(flight);
                        pipeline.selection_inflight_peak = pipeline
                            .selection_inflight_peak
                            .max(selection_flights.len());
                        continue;
                    }
                    PreparedSelectionDispatch::Other(parsed) => engine.dispatch_parsed_connection(
                        &client.subject_id,
                        connection,
                        parsed,
                        &RequestControl::new(&client.close, client.expires, &shutdown, deadline)
                            .with_commit(&|| crate::check_current(deadline)),
                    ),
                };
                #[cfg(not(all(feature = "sqlcipher", unix)))]
                let result = engine.dispatch_connection(
                    &client.subject_id,
                    connection,
                    &text,
                    &RequestControl::new(&client.close, client.expires, &shutdown, deadline)
                        .with_commit(&|| crate::check_current(deadline)),
                );
                pipeline.dispatch.record(started.elapsed());
                #[cfg(test)]
                if let Some(id) = trace_id {
                    network_metrics.trace().record(
                        subject,
                        connection,
                        id,
                        crate::net::trace::Stage::DispatchFinished,
                        Instant::now(),
                        engine.executions().report_since(executions_before),
                    );
                }
                match result {
                    Ok(DispatchResult::Data(result)) => send(client, &result),
                    Ok(DispatchResult::Publication(result)) => send(client, &result),
                    Ok(DispatchResult::Upload(result)) => send(client, &result),
                    Ok(DispatchResult::Event(commit)) => {
                        send(client, &commit.receipt());
                        last_broadcast_unavailable = broadcast_snapshot(
                            &engine,
                            &clients,
                            &mut pipeline.fanout,
                            Instant::now(),
                            engine.view(),
                        );
                    }
                    Err(code) => {
                        if code == "session_closed" {
                            pipeline.session_closed = pipeline.session_closed.saturating_add(1);
                        }
                        let id = request_id(&text);
                        send(
                            client,
                            &json!({"version":1,"kind":"result","id":id,"status":"rejected","code":code,"revision":engine.revision()}),
                        );
                        send(client, &snapshot(&engine, subject, engine.view()));
                    }
                }
            }
            Ok(Command::Disconnected {
                subject,
                connection,
            }) => {
                if clients
                    .get(&subject)
                    .is_some_and(|c| c.connection == connection)
                {
                    clients.remove(&subject);
                    engine.discard_connection_upload(subject, connection);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    // Revoke access and release queued work before waiting for extension cleanup.
    // The exit guard also stops the other owners when this actor unwinds.
    shutdown.store(true, Ordering::Release);
    #[cfg(all(feature = "sqlcipher", unix))]
    for flight in &selection_flights {
        flight.cancel();
    }
    engine.clear_uploads();
    drop(clients);
    // Refuse new work and release queued payloads before waiting for any task.
    // Advisory wakes retain no receiver or command ownership.
    drop(input);
    drop(control);
    #[cfg(all(feature = "sqlcipher", unix))]
    {
        drop(blocked);
        if let Err(error) = calculations.finish() {
            selection_failure.get_or_insert(error);
        }
        let no_clients = BTreeMap::new();
        while let Some(mut flight) = selection_flights.pop_front() {
            let finished = finish_selection_flight(
                &mut flight,
                &mut engine,
                &no_clients,
                &shutdown,
                &mut pipeline,
                &network_metrics,
            );
            debug_assert!(
                finished.continuation.is_none(),
                "stopped requests cannot continue"
            );
            if let Some(error) = finished.cleanup_error {
                selection_failure.get_or_insert(error);
            }
        }
    }
    let extension_result = engine.shutdown_extension();
    #[cfg(feature = "media")]
    let endpoint_result = media.map_or(Ok(()), |endpoint| endpoint.close());
    #[cfg(not(feature = "media"))]
    let endpoint_result = Ok(());
    #[cfg(all(feature = "sqlcipher", unix))]
    {
        let storage_result = engine.close_attached_storage();
        selection_failure
            .map_or(Ok(()), Err)
            .and(extension_result)
            .and(storage_result)
            .and(endpoint_result)
    }
    #[cfg(not(all(feature = "sqlcipher", unix)))]
    extension_result.and(endpoint_result)
}

#[cfg(test)]
mod tests;
