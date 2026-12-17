#![cfg(unix)]

// Explicitly invoked release-only performance measurements; no production scheduler or limits.
use ekdys_cli::host::widget::WidgetSession;
use ekdys_cli::host::{CallError, execute_authorized};
use ekdys_core::{Capability, Consent, Host, MAX_JSON_BYTES, Manifest};
use ekdys_executor::{Cancellation, DeadlineReport, ExecutionReport, MAX_SOURCE_BYTES};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

#[path = "support/worker.rs"]
mod worker_artifact;
const MANIFEST: &str = include_str!("../../../tests/fixtures/plugins/probe-js/plugin.json");
const PROBE: &str = include_str!("../../../tests/fixtures/plugins/probe-js/plugin.js");
const IDENTITY: &str = "globalThis.handle = x => x;";
const WIDGET_MANIFEST: &str = include_str!("../../../tests/fixtures/plugins/widget-js/plugin.json");
const WIDGET_SOURCE: &str = include_str!("../../../tests/fixtures/plugins/widget-js/plugin.js");
const WIDGET_INPUT: &str = r#"{"widgetVersion":1,"state":null,"event":null,"granted":[]}"#;

struct Work {
    source: String,
    input: String,
    expected: Value,
    authorized: bool,
    expected_error: Option<&'static str>,
    pre_spawn_rejection: bool,
    widget: bool,
}

struct LocalState {
    host: Host,
    manifest: Manifest,
    widget: Option<WidgetSession>,
    execution: ExecutionReport,
}

fn widget_snapshot(count: u64) -> Value {
    json!({"widgetVersion":1,"state":{"count":count},"view":{
        "trayLabel":"Counter",
        "statusItems":[{"id":"counter","label":format!("Count: {count}"),"action":"increment"}],
        "text":format!("Count: {count}"),"actions":[
            {"id":"increment","label":"Increment"},{"id":"reset","label":"Reset"}
        ]
    }})
}

impl Work {
    fn new(source: &str, input: String, authorized: bool) -> Self {
        Self {
            source: source.into(),
            expected: serde_json::from_str(&input).unwrap(),
            input,
            authorized,
            expected_error: None,
            pre_spawn_rejection: false,
            widget: false,
        }
    }

    fn normal(widget: bool) -> Self {
        let mut work = if widget {
            Self::new(WIDGET_SOURCE, WIDGET_INPUT.into(), true)
        } else {
            Self::new(PROBE, r#"{"text":"synthetic","sequence":1}"#.into(), true)
        };
        work.widget = widget;
        work
    }

    fn state(&self) -> Result<LocalState, CallError> {
        let (host, manifest) = sample_host(if self.widget {
            WIDGET_MANIFEST
        } else {
            MANIFEST
        })?;
        let widget = if self.widget {
            let session = WidgetSession::mount(&host, &manifest.name, |input| {
                let payload =
                    self.evaluate(&host, &manifest, input, &mut ExecutionReport::default())?;
                serde_json::to_string(&payload).map_err(|_| "invalid_output".into())
            })?;
            if serde_json::to_value(session.snapshot(&host)?).map_err(|_| "invalid_output")?
                != widget_snapshot(0)
                || session.revision() != 1
            {
                return Err("widget_mount_mismatch".into());
            }
            Some(session)
        } else {
            None
        };
        Ok(LocalState {
            host,
            manifest,
            widget,
            execution: ExecutionReport::default(),
        })
    }

    fn evaluate(
        &self,
        host: &Host,
        manifest: &Manifest,
        input: &str,
        execution: &mut ExecutionReport,
    ) -> Result<Value, CallError> {
        let mut evaluate = || {
            // An empty executable cannot spawn: a budget error rather than Spawn
            // proves rejection precedes process creation, without production hooks.
            let command = ekdys_executor::WorkerCommand::new(if self.pre_spawn_rejection {
                std::path::PathBuf::new()
            } else {
                worker_artifact::executable()
            });
            ekdys_executor::execute(
                command,
                &self.source,
                input,
                Duration::from_secs(1),
                &Cancellation::default(),
                execution,
            )
            .map_err(CallError::from)
        };
        if self.authorized {
            execute_authorized(host, &manifest.name, Capability::Echo, evaluate)
        } else {
            serde_json::from_str(&evaluate()?).map_err(|_| "invalid_output".into())
        }
    }

    fn invoke(&self, state: &mut LocalState) -> Result<(), CallError> {
        state.execution = ExecutionReport::default();
        let Some(session) = state.widget.as_mut() else {
            return if self.evaluate(
                &state.host,
                &state.manifest,
                &self.input,
                &mut state.execution,
            )? == self.expected
            {
                Ok(())
            } else {
                Err("payload_mismatch".into())
            };
        };
        let before =
            serde_json::to_value(session.snapshot(&state.host)?).map_err(|_| "invalid_output")?;
        let revision = session.revision();
        let count = before["state"]["count"]
            .as_u64()
            .ok_or("widget_state_mismatch")?;
        let action = session.action(&state.host, revision, "increment")?;
        let result = session.dispatch(&state.host, action, |input| {
            let payload =
                self.evaluate(&state.host, &state.manifest, input, &mut state.execution)?;
            serde_json::to_string(&payload).map_err(|_| "invalid_output".into())
        });
        let after =
            serde_json::to_value(session.snapshot(&state.host)?).map_err(|_| "invalid_output")?;
        if let Err(error) = result {
            if after != before || session.revision() != revision {
                return Err("widget_state_changed_on_failure".into());
            }
            return Err(error);
        }
        if after != widget_snapshot(count + 1) || session.revision() != revision + 1 {
            return Err("widget_transition_mismatch".into());
        }
        Ok(())
    }
}

fn sample_host(source: &str) -> Result<(Host, Manifest), CallError> {
    let manifest = Manifest::parse(source).map_err(|_| "invalid_manifest")?;
    let mut host = Host::new().map_err(|error| error.code())?;
    host.install(manifest.clone())
        .map_err(|error| error.code())?;
    host.decide(
        &manifest.name,
        Capability::Echo,
        Consent::Allow,
        Duration::from_secs(300),
    )
    .map_err(|error| error.code())?;
    host.enable(&manifest.name).map_err(|error| error.code())?;
    Ok((host, manifest))
}

fn recover_authorized(widget: bool) -> Result<(), CallError> {
    let work = Work::normal(widget);
    work.invoke(&mut work.state()?)
}

struct Sample {
    terminal_ms: f64,
    service_ms: f64,
    code: Option<&'static str>,
    observation: Option<CallObservation>,
}

struct CallObservation {
    scheduled: Instant,
    started: Instant,
    execution: ExecutionReport,
}

// Match both end-to-end and service tails to their own executor checkpoints.
// Select only after the load; no printing, extra clocks or locks in a call.
fn slow_calls(samples: &[Sample]) -> Value {
    let origin = samples
        .iter()
        .filter_map(|s| s.observation.as_ref().map(|o| o.scheduled))
        .min();
    let mut selected = std::collections::BTreeSet::new();
    for service in [false, true] {
        let mut indices: Vec<_> = (0..samples.len()).collect();
        let latency = |index: usize| {
            if service {
                samples[index].service_ms
            } else {
                samples[index].terminal_ms
            }
        };
        indices.sort_by(|&a, &b| latency(b).total_cmp(&latency(a)));
        selected.extend(indices.into_iter().take(8));
    }
    let rows: Vec<_> = selected
        .into_iter()
        .filter_map(|index| {
            let sample = &samples[index];
            let observed = sample.observation.as_ref()?;
            let origin = origin?;
            Some(json!({
                "raw_sample_index": index,
                "scheduled_us": observed.scheduled.duration_since(origin).as_micros(),
                "started_us": observed.started.duration_since(origin).as_micros(),
                "terminal_ms": sample.terminal_ms, "service_ms": sample.service_ms,
                "error": sample.code, "execution": observed.execution,
            }))
        })
        .collect();
    json!({
        "selection": "union of eight slowest terminal and eight slowest service calls; failures included",
        "clock": "parent monotonic microseconds since earliest admitted scheduled arrival; executor and worker keep their independent origins",
        "rows": rows,
    })
}

#[derive(Default)]
struct DeadlineDiagnostics {
    stages: std::collections::BTreeMap<&'static str, usize>,
    samples: Vec<Value>,
}

impl DeadlineDiagnostics {
    fn record(&mut self, report: DeadlineReport, sample: &Sample) {
        assert_eq!(sample.code, Some("worker_deadline_exceeded"));
        *self.stages.entry(report.stage.code()).or_default() += 1;
        if self.samples.len() < 8 {
            self.samples.push(json!({
                "progress": report, "service_ms": sample.service_ms,
                "terminal_ms": sample.terminal_ms,
            }));
        }
    }

    fn count(&self) -> usize {
        self.stages.values().sum()
    }
}

fn invoke(
    work: &Work,
    state: &mut LocalState,
    scheduled: Instant,
    active: &AtomicUsize,
    peak: &AtomicUsize,
    deadlines: &Mutex<DeadlineDiagnostics>,
) -> Sample {
    let started = Instant::now();
    let current = active.fetch_add(1, Ordering::Relaxed) + 1;
    peak.fetch_max(current, Ordering::Relaxed);
    let error = work.invoke(state).err();
    active.fetch_sub(1, Ordering::Relaxed);
    let finished = Instant::now();
    let sample = Sample {
        terminal_ms: finished.duration_since(scheduled).as_secs_f64() * 1000.0,
        service_ms: finished.duration_since(started).as_secs_f64() * 1000.0,
        code: error.map(CallError::code),
        observation: Some(CallObservation {
            scheduled,
            started,
            execution: state.execution,
        }),
    };
    if let Some(report) = error.and_then(CallError::deadline_report) {
        deadlines
            .lock()
            .expect("deadline diagnostics poisoned")
            .record(report, &sample);
    }
    sample
}

fn distribution(mut values: Vec<f64>) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    values.sort_by(f64::total_cmp);
    let at = |percent: usize| values[(values.len() * percent).div_ceil(100) - 1];
    let exceedances: std::collections::BTreeMap<_, _> = [10, 25, 50, 100]
        .into_iter()
        .map(|threshold| {
            let count = values.len() - values.partition_point(|value| *value <= threshold as f64);
            (threshold.to_string(), count)
        })
        .collect();
    json!({
        "samples": values.len(), "p50_ms": at(50), "p95_ms": at(95),
        "p99_ms": at(99), "max_ms": values.last(), "p99_reliable": values.len() >= 100,
        "p99_9_ms": (values.len() >= 1000).then(|| values[(values.len() * 999).div_ceil(1000) - 1]),
        "strictly_over_ms": exceedances,
        "method": "nearest_rank; n>=100 is minimal resolution, not confidence"
    })
}

struct PerformanceRun<'a> {
    profile: &'a str,
    scenario: &'a str,
    work: Arc<Work>,
    concurrency: usize,
}

impl PerformanceRun<'_> {
    fn report(
        &self,
        samples: Vec<Sample>,
        wall: Duration,
        load: Value,
        peak: usize,
        deadlines: DeadlineDiagnostics,
    ) -> Value {
        let mut summary = self.build_summary(samples, wall, load, peak, deadlines);
        self.finish_report(&mut summary, || recover_authorized(self.work.widget));
        summary
    }

    fn build_summary(
        &self,
        samples: Vec<Sample>,
        wall: Duration,
        load: Value,
        peak: usize,
        deadlines: DeadlineDiagnostics,
    ) -> Value {
        let started = samples.len();
        let success = samples
            .iter()
            .filter(|sample| sample.code.is_none())
            .count();
        let expected_errors = samples
            .iter()
            .filter(|sample| sample.code.is_some() && sample.code == self.work.expected_error)
            .count();
        let allowed_timeout = self.profile == "stress"
            && (self.scenario == "fixed_arrival"
                || (self.scenario == "small_authorized" && self.concurrency >= 16));
        let timeout_errors = samples
            .iter()
            .filter(|sample| {
                allowed_timeout
                    && sample.code != self.work.expected_error
                    && matches!(
                        sample.code,
                        Some("worker_deadline_exceeded" | "deadline_exceeded")
                    )
            })
            .count();
        let unexpected_errors = started - success - expected_errors - timeout_errors;
        let worker_timeouts = samples
            .iter()
            .filter(|sample| sample.code == Some("worker_deadline_exceeded"))
            .count();
        let vm_timeouts = samples
            .iter()
            .filter(|sample| sample.code == Some("deadline_exceeded"))
            .count();
        let mut errors = std::collections::BTreeMap::<&str, usize>::new();
        for code in samples.iter().filter_map(|sample| sample.code) {
            *errors.entry(code).or_default() += 1;
        }
        assert_eq!(
            worker_timeouts,
            deadlines.count(),
            "host deadline report missing"
        );
        json!({
            "profile": self.profile, "scenario": self.scenario,
            "workload": if self.work.widget { "widget" } else { "worker" },
            "route": if self.work.widget { "widget_state_view_action_commit" } else if self.work.pre_spawn_rejection { "pre_spawn_budget_rejection" } else if self.work.authorized { "host_ticket_worker_action_commit" } else { "worker_identity_only" },
            "host_scope": "one_in_memory_host_per_load_thread; read-only calls during workload",
            "session_scope": if self.work.widget { "one_mounted_session_per_load_thread; state_and_revision_advance_after_each_success" } else { "no_widget_session" },
            "initialization_timing": "wall includes per-thread host setup and optional mount; request latency excludes setup and mount",
            "input_size_scope": if self.work.widget { "initial_mount_input_only; subsequent_counter_state_and_event_are_bounded_dynamic_JSON" } else { "fixed_request_input" },
            "input_bytes": self.work.input.len(), "source_bytes": self.work.source.len(),
            "concurrency": self.concurrency, "max_in_flight": peak,
            "started": started, "success": success, "expected_errors": expected_errors,
            "unexpected_errors": unexpected_errors, "allowed_timeout": allowed_timeout,
            "timeout_errors": timeout_errors, "worker_timeouts": worker_timeouts, "vm_timeouts": vm_timeouts,
            "worker_deadlines": {
                "omitted": deadlines.count() - deadlines.samples.len(),
                "stages": deadlines.stages, "samples": deadlines.samples,
                "scope": "first parent observation; writes do not prove worker consumption; cleanup is excluded from exit observation",
                "timing": "per-call latency ends before benchmark diagnostic collection; wall/goodput include collection and contention; final JSON formatting excluded",
            },
            "started_error_rate": (started - success) as f64 / started as f64,
            "errors": errors, "wall_seconds": wall.as_secs_f64(),
            "goodput_per_second": success as f64 / wall.as_secs_f64(),
            "terminal_latency": distribution(samples.iter().map(|sample| sample.terminal_ms).collect()),
            "success_latency": distribution(samples.iter().filter(|sample| sample.code.is_none()).map(|sample| sample.terminal_ms).collect()),
            "service_latency": distribution(samples.iter().map(|sample| sample.service_ms).collect()),
            "slow_calls": slow_calls(&samples),
            "raw_samples": {
                "columns": ["terminal_ms", "service_ms", "error"],
                "rows": samples.iter().map(|sample| (sample.terminal_ms, sample.service_ms, sample.code)).collect::<Vec<_>>(),
                "order": "load thread then invocation within that thread; not global time order; every started call including failures",
                "scope": "original per-call timestamps; serialization after measured workload; rejected arrivals remain in load accounting",
            },
            "load": load,
            "stop_reason": "configured_bounded_workload_complete"
        })
    }

    fn finish_report(&self, summary: &mut Value, recover: impl FnOnce() -> Result<(), CallError>) {
        if summary["unexpected_errors"] != 0 {
            let started = Instant::now();
            // Only recovery evidence is caught; the original failure below
            // still terminates this run, even if this extra attempt panics.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(recover));
            let (succeeded, code, deadline) = match result {
                Ok(Ok(())) => (true, None, None),
                Ok(Err(error)) => (false, Some(error.code()), error.deadline_report()),
                Err(_) => (false, Some("recovery_panicked"), None),
            };
            summary["failure_recovery"] = json!({
                "succeeded": succeeded, "code": code, "worker_deadline": deadline,
                "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                "route": if self.work.widget { "new_host_new_mount_one_action" } else { "new_host_one_authorized_call" },
                "scope": "new normal operation after workload owners joined; no replay or recovery of prior widget state",
                "timing": "includes setup, optional mount, operation and cleanup; excluded from case wall and latency, included in tool elapsed time, CPU and timeout",
                "limits": "unchanged 1s host deadline and 100ms VM budget per worker invocation; widget mount and action each invoke a worker; no aggregate helper deadline",
            });
            summary["stop_reason"] = json!("unexpected_performance_failure");
        }
        println!("EKDYS_PERF_JSON {summary}");
        assert_eq!(
            summary["unexpected_errors"], 0,
            "unexpected performance failures"
        );
        if self.work.expected_error.is_some() {
            assert_eq!(summary["success"], 0, "expected failure was accepted");
        }
        assert!(
            summary["started"].as_u64().unwrap() > 0,
            "generator admitted no work"
        );
    }

    fn closed(&self, per_thread: usize) -> Value {
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let deadlines = Mutex::new(DeadlineDiagnostics::default());
        let start = Instant::now();
        let samples = thread::scope(|scope| {
            let handles: Vec<_> = (0..self.concurrency)
                .map(|_| {
                    scope.spawn(|| {
                        let mut state = self.work.state().expect("load setup must succeed");
                        (0..per_thread)
                            .map(|_| {
                                invoke(
                                    &self.work,
                                    &mut state,
                                    Instant::now(),
                                    &active,
                                    &peak,
                                    &deadlines,
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|handle| handle.join().unwrap())
                .collect()
        });
        self.report(
            samples,
            start.elapsed(),
            json!({ "model": "closed_loop", "attempted": self.concurrency * per_thread, "admission_rejected": 0 }),
            peak.load(Ordering::Relaxed),
            deadlines.into_inner().expect("deadline diagnostics poisoned"),
        )
    }

    fn open(&self, offered_per_second: u32, seconds: u32) -> Value {
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let deadlines = Mutex::new(DeadlineDiagnostics::default());
        let attempted = offered_per_second as usize * seconds as usize;
        assert!(attempted <= 20_000);
        let mut rejected = 0;
        let mut generator_late = 0;
        let mut max_late = Duration::ZERO;
        let scheduled_duration = Duration::from_secs(u64::from(seconds));
        let mut completed_schedule = Duration::ZERO;
        let start = Instant::now();
        let samples = thread::scope(|scope| {
            let mut senders = Vec::<SyncSender<Instant>>::new();
            let mut handles = Vec::new();
            for _ in 0..self.concurrency {
                let (sender, receiver) = mpsc::sync_channel(0);
                senders.push(sender);
                let active = &active;
                let peak = &peak;
                let deadlines = &deadlines;
                handles.push(scope.spawn(move || {
                    let mut state = self.work.state().expect("load setup must succeed");
                    receiver
                        .into_iter()
                        .map(|scheduled| {
                            invoke(&self.work, &mut state, scheduled, active, peak, deadlines)
                        })
                        .collect::<Vec<_>>()
                }));
            }
            // Start after receivers exist; no unbounded queue or catch-up threads.
            let origin = start + Duration::from_millis(20);
            for index in 0..attempted {
                let scheduled =
                    origin + Duration::from_secs_f64(index as f64 / f64::from(offered_per_second));
                if let Some(delay) = scheduled.checked_duration_since(Instant::now()) {
                    thread::sleep(delay);
                }
                let late = Instant::now().saturating_duration_since(scheduled);
                if late > Duration::from_secs_f64(1.0 / f64::from(offered_per_second)) {
                    generator_late += 1;
                }
                max_late = max_late.max(late);
                let admitted = senders
                    .iter()
                    .cycle()
                    .skip(index % self.concurrency)
                    .take(self.concurrency)
                    .any(|sender| match sender.try_send(scheduled) {
                        Ok(()) => true,
                        Err(TrySendError::Full(_)) => false,
                        Err(TrySendError::Disconnected(_)) => {
                            panic!("performance worker disconnected")
                        }
                    });
                if !admitted {
                    rejected += 1;
                }
            }
            let end = origin + scheduled_duration;
            if let Some(delay) = end.checked_duration_since(Instant::now()) {
                thread::sleep(delay);
            }
            completed_schedule = start.elapsed();
            drop(senders);
            handles
                .into_iter()
                .flat_map(|handle| handle.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(attempted, samples.len() + rejected);
        self.report(
            samples,
            start.elapsed(),
            json!({
                "model": "fixed_arrival_zero_queue", "offered_per_second": offered_per_second,
                "attempted": attempted, "admission_rejected": rejected,
                "scheduled_seconds": seconds, "schedule_wall_seconds": completed_schedule.as_secs_f64(),
                "drain_seconds": start.elapsed().saturating_sub(completed_schedule).as_secs_f64(),
                "generator_late": generator_late, "generator_max_late_ms": max_late.as_secs_f64() * 1000.0,
                "generator_late_threshold_ms": 1000.0 / f64::from(offered_per_second),
                "admission_rejected_latency": "not sampled; counted separately, never reported as success"
            }),
            peak.load(Ordering::Relaxed),
            deadlines.into_inner().expect("deadline diagnostics poisoned"),
        )
    }
}

#[test]
fn rare_slow_calls_and_failed_samples_remain_visible_beyond_the_percentile() {
    let run = PerformanceRun {
        profile: "standard",
        scenario: "small_authorized",
        work: Arc::new(Work::normal(false)),
        concurrency: 1,
    };
    let mut samples: Vec<_> = (0..998)
        .map(|_| Sample {
            terminal_ms: 1.0,
            service_ms: 0.5,
            code: None,
            observation: None,
        })
        .collect();
    samples.push(Sample {
        terminal_ms: 25.0,
        service_ms: 10.0,
        code: None,
        observation: None,
    });
    samples.push(Sample {
        terminal_ms: 150.0,
        service_ms: 100.0,
        code: Some("payload_mismatch"),
        observation: None,
    });
    let origin = Instant::now();
    for (index, sample) in samples.iter_mut().enumerate() {
        sample.observation = Some(CallObservation {
            scheduled: origin + Duration::from_millis(index as u64),
            started: origin + Duration::from_millis(index as u64 + 1),
            execution: ExecutionReport {
                elapsed_us: Some(index as u64),
                ..ExecutionReport::default()
            },
        });
    }
    let report = run.build_summary(
        samples,
        Duration::from_secs(2),
        json!({"attempted":1002,"admission_rejected":2}),
        1,
        DeadlineDiagnostics::default(),
    );
    let latency = &report["terminal_latency"];
    assert_eq!(latency["p99_ms"], 1.0);
    assert_eq!(latency["p99_9_ms"], 25.0);
    assert_eq!(latency["max_ms"], 150.0);
    assert_eq!(
        latency["strictly_over_ms"],
        json!({"10":2,"25":1,"50":1,"100":1})
    );
    assert_eq!(report["service_latency"]["strictly_over_ms"]["100"], 0);
    assert_eq!(report["success_latency"]["max_ms"], 25.0);
    assert_eq!(report["unexpected_errors"], 1);
    assert_eq!(
        report["raw_samples"]["rows"].as_array().unwrap().len(),
        1000
    );
    assert_eq!(
        report["raw_samples"]["rows"][999],
        json!([150.0, 100.0, "payload_mismatch"])
    );
    assert_eq!(report["load"]["attempted"], 1002);
    assert_eq!(report["load"]["admission_rejected"], 2);
    let tails = report["slow_calls"]["rows"].as_array().unwrap();
    assert!(tails.len() <= 16);
    let failed = tails
        .iter()
        .find(|row| row["raw_sample_index"] == 999)
        .unwrap();
    assert_eq!(failed["terminal_ms"], 150.0);
    assert_eq!(failed["service_ms"], 100.0);
    assert_eq!(failed["error"], "payload_mismatch");
    assert_eq!(failed["execution"]["elapsed_us"], 999);
    assert_eq!(failed["scheduled_us"], 999_000);
    assert_eq!(failed["started_us"], 1_000_000);
}

#[test]
fn slow_calls_keep_service_tails_even_when_arrival_delay_dominates_other_calls() {
    let origin = Instant::now();
    let samples: Vec<_> = (0..20)
        .map(|index| {
            let (terminal_ms, service_ms) = if index < 8 {
                (200.0 + index as f64, 1.0)
            } else {
                (20.0 + index as f64, 20.0 + index as f64)
            };
            Sample {
                terminal_ms,
                service_ms,
                code: (index == 19).then_some("worker_transport"),
                observation: Some(CallObservation {
                    scheduled: origin,
                    started: origin + Duration::from_secs_f64((terminal_ms - service_ms) / 1000.0),
                    execution: ExecutionReport::default(),
                }),
            }
        })
        .collect();
    let report = slow_calls(&samples);
    let rows = report["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 16);
    assert_eq!(
        rows.iter()
            .map(|row| row["raw_sample_index"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        (0..8).chain(12..20).collect::<Vec<_>>()
    );
    assert_eq!(rows[15]["error"], "worker_transport");
    assert_eq!(rows[15]["service_ms"], 39.0);
    assert_eq!(slow_calls(&[])["rows"], json!([]));
}

#[test]
fn fixed_arrival_timeouts_fail_normal_load_remain_capacity_loss_under_stress_and_recover() {
    let stalled = Arc::new(Work::new("while (true) {}", "null".into(), true));
    let normal = PerformanceRun {
        profile: "standard",
        scenario: "fixed_arrival",
        work: Arc::clone(&stalled),
        concurrency: 1,
    };
    assert!(std::panic::catch_unwind(|| normal.open(1, 1)).is_err());

    let overload = PerformanceRun {
        profile: "stress",
        scenario: "fixed_arrival",
        work: stalled,
        concurrency: 1,
    }
    .open(1, 1);
    assert_eq!(overload["started"], 1);
    assert_eq!(overload["success"], 0);
    assert_eq!(overload["timeout_errors"], 1);
    assert_eq!(overload["vm_timeouts"], 1);
    assert_eq!(overload["unexpected_errors"], 0);
    assert_eq!(overload["started_error_rate"], 1.0);
    assert_eq!(overload["worker_deadlines"]["samples"], json!([]));
    assert_eq!(overload["worker_deadlines"]["stages"], json!({}));
    assert!(overload.get("failure_recovery").is_none());

    let recovery = PerformanceRun {
        profile: "standard",
        scenario: "recovery_authorized",
        work: Arc::new(Work::normal(false)),
        concurrency: 1,
    }
    .closed(1);
    assert_eq!(recovery["success"], 1);
    assert_eq!(recovery["unexpected_errors"], 0);
    assert_eq!(recovery["timeout_errors"], 0);
    assert_eq!(recovery["worker_deadlines"]["samples"], json!([]));
    assert!(recovery.get("failure_recovery").is_none());
}

#[test]
fn unexpected_worker_and_widget_failures_record_new_authorized_operations_before_failing() {
    for widget in [false, true] {
        let source = if widget {
            format!(
                "{WIDGET_SOURCE}\nconst normalHandle = globalThis.handle; \
                 globalThis.handle = input => {{ if (input.event !== null) {{ while (true) {{}} }} \
                 return normalHandle(input); }};"
            )
        } else {
            "while (true) {}".into()
        };
        let mut work = Work::normal(widget);
        work.source = source;
        let run = PerformanceRun {
            profile: "standard",
            scenario: "fixed_arrival",
            work: Arc::new(work),
            concurrency: 1,
        };
        let mut state = run.work.state().unwrap();
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let deadlines = Mutex::new(DeadlineDiagnostics::default());
        let started = Instant::now();
        let failed = invoke(&run.work, &mut state, started, &active, &peak, &deadlines);
        assert_eq!(failed.code, Some("deadline_exceeded"));
        assert_eq!(active.load(Ordering::Relaxed), 0);
        drop(state);
        let mut summary = run.build_summary(
            vec![failed],
            started.elapsed(),
            json!({"model":"single_fault_regression","admission_rejected":0}),
            peak.load(Ordering::Relaxed),
            deadlines.into_inner().unwrap(),
        );
        let original = summary.clone();
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run.finish_report(&mut summary, || recover_authorized(widget));
        }));
        assert!(failure.is_err(), "recovery must not accept the failed case");
        let recovery = summary.get("failure_recovery").unwrap();
        assert_eq!(recovery["succeeded"], true);
        assert_eq!(recovery["code"], Value::Null);
        assert_eq!(recovery["worker_deadline"], Value::Null);
        assert!(recovery["elapsed_ms"].as_f64().unwrap() > 0.0);
        assert_eq!(
            recovery["route"],
            if widget {
                "new_host_new_mount_one_action"
            } else {
                "new_host_one_authorized_call"
            }
        );
        assert_eq!(summary["unexpected_errors"], 1);
        assert_eq!(summary["success"], 0);
        assert_eq!(summary["errors"]["deadline_exceeded"], 1);
        let object = summary.as_object_mut().unwrap();
        object.remove("failure_recovery");
        object.insert("stop_reason".into(), original["stop_reason"].clone());
        assert_eq!(
            summary, original,
            "recovery must not alter case measurements"
        );
    }
}

#[test]
fn recovery_failure_and_panic_preserve_original_error_and_expected_cases_do_no_extra_work() {
    let work = Arc::new(Work::normal(false));
    let run = PerformanceRun {
        profile: "standard",
        scenario: "small_authorized",
        work: Arc::clone(&work),
        concurrency: 1,
    };
    let summary = |code| {
        run.build_summary(
            vec![Sample {
                terminal_ms: 7.0,
                service_ms: 5.0,
                code,
                observation: None,
            }],
            Duration::from_millis(9),
            json!({"admission_rejected":0}),
            1,
            DeadlineDiagnostics::default(),
        )
    };
    for panicked in [false, true] {
        let mut report = summary(Some("payload_mismatch"));
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run.finish_report(&mut report, || {
                if panicked {
                    panic!("synthetic recovery panic");
                }
                let mut state = work.state()?;
                state
                    .host
                    .disable(&state.manifest.name)
                    .map_err(|error| error.code())?;
                work.invoke(&mut state)
            });
        }))
        .unwrap_err();
        assert!(
            failure
                .downcast_ref::<String>()
                .unwrap()
                .contains("unexpected performance failures"),
            "the original case assertion must remain the final failure"
        );
        assert_eq!(report["failure_recovery"]["succeeded"], false);
        assert_eq!(
            report["failure_recovery"]["code"],
            if panicked {
                "recovery_panicked"
            } else {
                "plugin_disabled"
            }
        );
        assert_eq!(report["errors"]["payload_mismatch"], 1);
        assert_eq!(report["unexpected_errors"], 1);
        assert_eq!(report["wall_seconds"], 0.009);
        assert_eq!(report["terminal_latency"]["max_ms"], 7.0);
    }
    let mut successful = summary(None);
    run.finish_report(&mut successful, || {
        panic!("successful cases must not recover")
    });
    assert!(successful.get("failure_recovery").is_none());

    let mut expected = Work::normal(false);
    expected.expected_error = Some("script_execution");
    let expected_run = PerformanceRun {
        work: Arc::new(expected),
        ..run
    };
    let mut report = expected_run.build_summary(
        vec![Sample {
            terminal_ms: 7.0,
            service_ms: 5.0,
            code: Some("script_execution"),
            observation: None,
        }],
        Duration::from_millis(9),
        json!({"admission_rejected":0}),
        1,
        DeadlineDiagnostics::default(),
    );
    expected_run.finish_report(&mut report, || panic!("expected failures must not recover"));
    assert!(report.get("failure_recovery").is_none());
}

#[test]
fn host_deadline_report_budget_preserves_all_failures_and_normal_load_rejects_them() {
    // The actual transport/cleanup/recovery journey lives in executor supervision.
    // Repeated metadata here isolates report retention from OS scheduling.
    let report = DeadlineReport {
        stage: ekdys_executor::DeadlineStage::Exchange,
        elapsed_ms: 1_000,
        spawn_started_ms: Some(2),
        spawn_finished_ms: Some(5),
        request_frame_bytes: 100,
        request_written: 100,
        response_received: 0,
        response_frame_bytes: None,
        response_eof: false,
        worker_exited: false,
    };
    let samples = || {
        (0..11)
            .map(|_| Sample {
                terminal_ms: 1_001.0,
                service_ms: 1_000.0,
                code: Some("worker_deadline_exceeded"),
                observation: None,
            })
            .collect::<Vec<_>>()
    };
    let diagnostics = || {
        let mut deadlines = DeadlineDiagnostics::default();
        for sample in samples() {
            deadlines.record(report, &sample);
        }
        assert_eq!(deadlines.count(), 11);
        assert_eq!(
            deadlines.samples.len(),
            8,
            "retention must be bounded before serialization"
        );
        deadlines
    };
    let work = Arc::new(Work::new(PROBE, "null".into(), true));
    let performance_run = |profile| PerformanceRun {
        profile,
        scenario: "fixed_arrival",
        work: Arc::clone(&work),
        concurrency: 1,
    };
    let load = json!({"admission_rejected":0});
    let mut overload = performance_run("stress").build_summary(
        samples(),
        Duration::from_secs(11),
        load.clone(),
        1,
        diagnostics(),
    );
    performance_run("stress").finish_report(&mut overload, || {
        panic!("allowed stress timeouts must not recover")
    });
    assert_eq!(overload["started"], 11);
    assert_eq!(overload["success"], 0);
    assert_eq!(overload["timeout_errors"], 11);
    assert_eq!(overload["worker_deadlines"]["stages"]["exchange"], 11);
    assert_eq!(
        overload["worker_deadlines"]["samples"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    assert_eq!(overload["worker_deadlines"]["omitted"], 3);
    let expected_report = serde_json::to_value(report).unwrap();
    for sample in overload["worker_deadlines"]["samples"].as_array().unwrap() {
        assert_eq!(sample["progress"], expected_report);
    }
    let standard = performance_run("standard").build_summary(
        samples(),
        Duration::from_secs(11),
        load,
        1,
        diagnostics(),
    );
    assert_eq!(standard["unexpected_errors"], 11);
    assert_eq!(standard["timeout_errors"], 0);
    assert_eq!(standard["worker_deadlines"], overload["worker_deadlines"]);
    assert!(standard.get("failure_recovery").is_none());
}

#[test]
#[ignore = "bounded local performance workload; run explicitly with --release --ignored --nocapture"]
fn execution_capacity() {
    fn require_release() {
        #[cfg(debug_assertions)]
        panic!("performance workloads require --release");
    }
    require_release();
    let profile = std::env::var("EKDYS_PERF_PROFILE").unwrap_or_else(|_| "standard".into());
    assert!(matches!(
        profile.as_str(),
        "smoke" | "standard" | "stress" | "soak"
    ));
    let workload = std::env::var("EKDYS_PERF_WORKLOAD").unwrap_or_else(|_| "worker".into());
    assert!(matches!(workload.as_str(), "worker" | "widget"));
    let small = Arc::new(Work::normal(workload == "widget"));
    let performance_run = |scenario, work, concurrency| PerformanceRun {
        profile: &profile,
        scenario,
        work,
        concurrency,
    };
    // Warm-up is separate from all reported measurements.
    small.invoke(&mut small.state().unwrap()).unwrap();
    if profile == "soak" {
        performance_run("sustained_60_seconds", small, 8).open(100, 60);
        return;
    }
    let iterations = if profile == "smoke" { 2 } else { 32 };
    for concurrency in if profile == "stress" {
        [1, 16, 32]
    } else {
        [1, 4, 8]
    } {
        performance_run("small_authorized", Arc::clone(&small), concurrency).closed(iterations);
    }
    let seconds = if profile == "smoke" { 1 } else { 3 };
    for rate in if profile == "stress" {
        [1000, 5000]
    } else {
        [100, 1000]
    } {
        performance_run("fixed_arrival", Arc::clone(&small), 8).open(rate, seconds);
    }
    if workload == "widget" {
        performance_run("recovery_authorized", small, 1).closed(iterations);
        return;
    }
    let input = format!("\"{}\"", "x".repeat(MAX_JSON_BYTES - 2));
    assert_eq!(input.len(), MAX_JSON_BYTES);
    performance_run(
        "exact_64k_input_output",
        Arc::new(Work::new(IDENTITY, input, false)),
        4,
    )
    .closed(iterations);
    let source = format!(
        "{IDENTITY}{}",
        " ".repeat(MAX_SOURCE_BYTES - IDENTITY.len())
    );
    assert_eq!(source.len(), MAX_SOURCE_BYTES);
    performance_run(
        "exact_source_limit",
        Arc::new(Work::new(&source, "null".into(), false)),
        4,
    )
    .closed(iterations);
    for (scenario, source, input, expected) in [
        (
            "source_limit_plus_one_rejected",
            format!("{source} "),
            "null".into(),
            "source_too_large",
        ),
        (
            "input_limit_plus_one_rejected",
            IDENTITY.into(),
            format!("\"{}\"", "x".repeat(MAX_JSON_BYTES - 1)),
            "invalid_input",
        ),
    ] {
        let mut work = Work::new(&source, input, false);
        work.expected_error = Some(expected);
        work.pre_spawn_rejection = true;
        performance_run(scenario, Arc::new(work), 1).closed(iterations);
    }
    for (scenario, source, expected) in [
        (
            "exception_storm",
            "throw new Error('synthetic');",
            "script_execution",
        ),
        ("vm_timeout_storm", "while (true) {}", "deadline_exceeded"),
    ] {
        let mut work = Work::new(source, "null".into(), true);
        work.expected_error = Some(expected);
        performance_run(scenario, Arc::new(work), 4).closed(if profile == "smoke" { 1 } else { 4 });
    }
    performance_run("recovery_authorized", small, 1).closed(iterations);
}
