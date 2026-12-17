//! Bounded optional-consumer delivery, authorization rechecks and cancellation.

use ekdys_core::{CallTicket, Capability, Contribution, parse_json};
use ekdys_executor::{Cancellation, ExecutionReport};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

use super::ServerError;
use super::protocol::{Emission, Invocation, fields, identifier, text};
use super::{Commit, Delivery, EXTENSION_CAPS, Engine, HandlerInput, InFlight, RequestControl};

const EXTENSION_QUEUE: usize = 8;
const EXTENSION_TIMEOUT: Duration = Duration::from_secs(1);

impl Engine {
    fn record_extension_failure(&mut self, error: ServerError) {
        self.metrics.extension_failed = self.metrics.extension_failed.saturating_add(1);
        self.metrics.extension_last_error = Some(error);
    }

    fn permits(&self) -> Result<[CallTicket; 3], &'static str> {
        let id = &self
            .extension
            .as_ref()
            .ok_or("extension_unavailable")?
            .manifest()
            .name;
        Ok([
            self.host
                .begin_call(id, Capability::EventSubscribe)
                .map_err(|e| e.code())?,
            self.host
                .begin_call(id, Capability::EventRead)
                .map_err(|e| e.code())?,
            self.host
                .begin_call(id, Capability::AppInvoke)
                .map_err(|e| e.code())?,
        ])
    }

    pub(super) fn check_extension_access(&self) -> Result<(), &'static str> {
        let manifest = self
            .extension
            .as_ref()
            .ok_or("extension_unavailable")?
            .manifest();
        let capabilities: &[_] = if manifest.api_import().is_some() {
            &[Capability::AppInvoke]
        } else {
            &EXTENSION_CAPS
        };
        for &capability in capabilities {
            self.host
                .check_call(&manifest.name, capability)
                .map_err(|e| e.code())?;
        }
        Ok(())
    }

    pub(super) fn check_delivery(&self, tickets: &[CallTicket; 3]) -> Result<(), &'static str> {
        let id = &self
            .extension
            .as_ref()
            .ok_or("extension_unavailable")?
            .manifest()
            .name;
        for (ticket, capability) in tickets.iter().zip(EXTENSION_CAPS) {
            self.host
                .validate_call(id, ticket, capability)
                .map_err(|e| e.code())?;
        }
        Ok(())
    }

    fn check_application_delivery(&self, delivery: &Delivery) -> Result<(), &'static str> {
        self.host
            .validate_call(
                &self.app.manifest().name,
                &delivery.app_ticket,
                Capability::AppHandle,
            )
            .map_err(|e| e.code())?;
        self.check_delivery(&delivery.tickets)?;
        if Instant::now() >= delivery.deadline {
            return Err("extension_expired");
        }
        Ok(())
    }

    pub(super) fn enqueue(&mut self, event: &Value, emission: Emission) {
        let Some(extension) = &self.extension else {
            return;
        };
        // Filter against the admitted immutable declaration before acquiring
        // tickets, queue capacity or an execution owner. A match grants nothing.
        if !extension
            .manifest()
            .contributions
            .iter()
            .any(|contribution| match contribution {
                Contribution::EventSubscription {
                    topic: subscribed, ..
                } => subscribed == &emission.topic,
                _ => false,
            })
        {
            return;
        }
        self.prune_extension();
        let Ok(tickets) = self.permits() else {
            return;
        };
        let Ok(app_ticket) = self
            .host
            .begin_call(&self.app.manifest().name, Capability::AppHandle)
        else {
            return;
        };
        if self.queue.len() >= EXTENSION_QUEUE {
            self.metrics.extension_dropped = self.metrics.extension_dropped.saturating_add(1);
            return;
        }
        let deadline = Instant::now() + EXTENSION_TIMEOUT;
        // Move the admitted payload once, only after every admission check.
        let mut event = json!({"id":event["id"],"causation":event["causation"],"source":self.app.manifest().name,"actor":event["source"],"object":"main","depth":0});
        let envelope = event.as_object_mut().expect("host envelope is an object");
        envelope.insert("topic".into(), Value::String(emission.topic));
        envelope.insert("payload".into(), emission.payload);
        self.queue.push_back(Delivery {
            event,
            tickets,
            app_ticket,
            revision: self.revision,
            input_revision: self.input_revision,
            deadline,
        });
        self.metrics.extension_queue_peak = self.metrics.extension_queue_peak.max(self.queue.len());
        self.start_next();
    }

    fn start_next(&mut self) {
        if self.inflight.is_some() || self.execution_failure().is_some() {
            return;
        }
        while let Some(delivery) = self.queue.pop_front() {
            if let Err(code) = self.check_application_delivery(&delivery) {
                self.record_extension_failure(code.into());
                continue;
            }
            let Some(extension) = &self.extension else {
                return;
            };
            let extension = Arc::clone(extension);
            // The closure owns this encoded copy even if thread creation or
            // evaluation fails; the original delivery stays with the actor.
            let input = Zeroizing::new(
                serde_json::to_string(&HandlerInput {
                    event_version: 1,
                    state: &Value::Null,
                    event: &delivery.event,
                })
                .expect("validated handler input must serialize"),
            );
            let evaluate = Arc::clone(&self.evaluate);
            let cancellation = Cancellation::default();
            let child_cancellation = cancellation.clone();
            let deadline = delivery.deadline;
            match thread::Builder::new()
                .name("ekdys-event-extension".into())
                .spawn(move || {
                    let mut report = ExecutionReport::default();
                    let cancelled =
                        || child_cancellation.is_cancelled() || Instant::now() >= deadline;
                    let result = evaluate(extension.program(), &input, &cancelled, &mut report)
                        .map(Zeroizing::new)
                        .map_err(|error| {
                            if error.code() == "worker_cancelled" && Instant::now() >= deadline {
                                "extension_expired".into()
                            } else {
                                error
                            }
                        });
                    // Keep only the protected result while waiting for join.
                    drop(input);
                    (result, report)
                }) {
                Ok(thread) => {
                    self.inflight = Some(InFlight {
                        delivery,
                        cancellation,
                        thread,
                    });
                    return;
                }
                Err(_) => {
                    self.record_extension_failure("extension_spawn_failed".into());
                }
            }
        }
    }

    pub fn has_extension_work(&self) -> bool {
        self.inflight.is_some() || !self.queue.is_empty()
    }

    pub fn poll_extension(&mut self) -> Option<Result<Commit, &'static str>> {
        self.poll_extension_checked(&|_| Ok(()))
    }

    /// Trusted ingress rechecks its current authority at the extension commit.
    /// The extension keeps its original event deadline and Host call tickets.
    pub fn poll_extension_checked(
        &mut self,
        current: &dyn Fn(Instant) -> Result<(), &'static str>,
    ) -> Option<Result<Commit, &'static str>> {
        self.prune_extension();
        if !self
            .inflight
            .as_ref()
            .is_some_and(|flight| flight.thread.is_finished())
        {
            self.start_next();
            return None;
        }
        let flight = self.inflight.take()?;
        let (result, report) = flight
            .thread
            .join()
            .unwrap_or_else(|_| (Err("extension_panicked".into()), ExecutionReport::default()));
        self.executions
            .extension(result.as_ref().err().copied(), report);
        let result = result.and_then(|raw| self.complete_extension(raw, &flight.delivery, current));
        self.observe_execution_failure(result.as_ref().err().copied());
        if let Err(error) = &result {
            self.record_extension_failure(*error);
        }
        self.start_next();
        match result {
            Ok(Some(commit)) => Some(Ok(commit)),
            Ok(None) => None,
            Err(error) => Some(Err(error.code())),
        }
    }

    /// Stop obsolete delivery without taking its execution owner or discarding
    /// work accepted after an explicit authorization/dependency recovery.
    pub(super) fn prune_extension(&mut self) {
        if let Some(flight) = &self.inflight
            && !flight.cancellation.is_cancelled()
            && self.check_application_delivery(&flight.delivery).is_err()
        {
            flight.cancellation.cancel();
        }
        // The bounded FIFO contains tickets in admission order. Generations
        // never wrap or revive, so only an obsolete prefix can precede the
        // first currently valid entry. Check that entry once per observation;
        // start_next still rechecks every entry before starting execution.
        while let Some(code) = self
            .queue
            .front()
            .and_then(|delivery| self.check_application_delivery(delivery).err())
        {
            self.queue.pop_front();
            self.record_extension_failure(code.into());
        }
    }

    fn complete_extension(
        &mut self,
        raw: Zeroizing<String>,
        delivery: &Delivery,
        current: &dyn Fn(Instant) -> Result<(), &'static str>,
    ) -> Result<Option<Commit>, ServerError> {
        self.check_application_delivery(delivery)?;
        if raw.len() > 4_096 {
            return Err("invalid_extension_output".into());
        }
        let mut output = parse_json(&raw).map_err(|_| "invalid_extension_output")?;
        drop(raw);
        fields(&output, &["eventVersion", "invocation"]).map_err(|_| "invalid_extension_output")?;
        if output["eventVersion"].as_f64() != Some(1.0) {
            return Err("invalid_extension_output".into());
        }
        if output["invocation"].is_null() {
            return Ok(None);
        }
        let ekdys_core::JsonObject(invocation) = serde_json::from_value::<
            ekdys_core::JsonObject<Invocation>,
        >(output["invocation"].take())
        .map_err(|_| "invalid_extension_output")?;
        if !identifier(&invocation.action) || !text(&invocation.value, ekdys_core::MAX_PLUGIN_INPUT_BYTES, false) {
            return Err("invalid_extension_output".into());
        }
        let view = self.view()?;
        self.validate_input_revisions(view, delivery.revision, delivery.input_revision)?;
        Self::validate_public_input(view, &invocation.action, &invocation.value)?;
        let source = &self
            .extension
            .as_ref()
            .ok_or("extension_unavailable")?
            .manifest()
            .name;
        let event = json!({"causation":delivery.event["id"],"source":source,"object":"main","kind":"invoke","action":invocation.action,"value":invocation.value,"depth":1});
        let check = || current(delivery.deadline);
        check()?;
        let control = RequestControl::extension(delivery.deadline).with_commit(&check);
        let commit = self.apply(event, None, Some(&delivery.tickets), Some(&control))?;
        self.metrics.extension_committed = self.metrics.extension_committed.saturating_add(1);
        Ok(Some(commit))
    }

    pub(super) fn cancel_extension(&mut self) {
        self.queue.clear();
        if let Some(inflight) = &self.inflight {
            inflight.cancellation.cancel();
        }
    }

    /// Stop delivery and reclaim the current owner without committing late output.
    pub fn shutdown_extension(&mut self) -> Result<(), &'static str> {
        self.cancel_extension();
        let Some(flight) = self.inflight.take() else {
            return self.execution_failure().map_or(Ok(()), Err);
        };
        let result = match flight.thread.join() {
            Ok((result, report)) => {
                self.executions
                    .extension(result.as_ref().err().copied(), report);
                match result {
                    Ok(_) => Ok(()),
                    Err(error) if error.code() == "worker_cancelled" => Ok(()),
                    Err(error) => Err(error),
                }
            }
            Err(_) => Err("extension_panicked".into()),
        };
        if let Err(error) = result {
            self.record_extension_failure(error);
        }
        self.observe_execution_failure(result.err());
        self.execution_failure()
            .map_or(result.map_err(ServerError::code), Err)
    }
}
