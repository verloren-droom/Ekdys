//! Opt-in, fixture-owned request timings. Neither contents nor authority are retained.

use ekdys_executor::ExecutionReport;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

// Owned only by the actor currently recording a synchronous phase. These
// diagnostic spans disappear entirely from ordinary production builds.
thread_local! {
    static SUBPHASES: RefCell<Option<Vec<SubphaseWork>>> = const { RefCell::new(None) };
}

struct SubphaseWork {
    name: &'static str,
    started: WorkStart,
    finished: Instant,
    cpu: Option<std::time::Duration>,
}

pub(crate) struct Subphase(Option<(&'static str, WorkStart)>);

pub(crate) fn subphase(name: &'static str) -> Subphase {
    let enabled = SUBPHASES.with(|phases| phases.borrow().is_some());
    Subphase(enabled.then(|| (name, WorkStart::now())))
}

impl Drop for Subphase {
    fn drop(&mut self) {
        if let Some((name, started)) = self.0.take() {
            let finished = Instant::now();
            let cpu = thread_cpu();
            SUBPHASES.with(|phases| {
                let mut phases = phases.borrow_mut();
                let phases = phases.as_mut().expect("subphase remains within actor work");
                assert!(phases.len() < 8, "actor subphase capacity exceeded");
                phases.push(SubphaseWork {
                    name,
                    started,
                    finished,
                    cpu,
                });
            });
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct RequestTrace(Arc<Shared>);

#[derive(Default)]
struct Shared {
    enabled: AtomicBool,
    state: Mutex<Option<State>>,
}

struct State {
    start: Instant,
    capacity: usize,
    snapshot: Snapshot,
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct Snapshot {
    dropped: u64,
    parse_failed: u64,
    linux_clock_anchor: Option<ClockAnchor>,
    samples: Vec<Sample>,
}

/// Bounds the shared request origin on Linux's kernel monotonic clock. Keep
/// the sampling interval instead of treating two separate reads as simultaneous.
#[derive(Clone, Serialize)]
struct ClockAnchor {
    start_lower_ns: u64,
    start_upper_ns: u64,
}

fn linux_clock_anchor(start: Instant) -> Option<ClockAnchor> {
    #[cfg(target_os = "linux")]
    {
        let before = Instant::now();
        let time = nix::time::clock_gettime(nix::time::ClockId::CLOCK_MONOTONIC)
            .expect("diagnostic monotonic clock unavailable");
        let after = Instant::now();
        let monotonic = std::time::Duration::new(
            time.tv_sec().try_into().unwrap(),
            time.tv_nsec().try_into().unwrap(),
        );
        let origin_at = |observed| {
            let origin = if start >= observed {
                monotonic.checked_add(start.duration_since(observed))
            } else {
                monotonic.checked_sub(observed.duration_since(start))
            }?;
            u64::try_from(origin.as_nanos()).ok()
        };
        Some(ClockAnchor {
            start_lower_ns: origin_at(after)?,
            start_upper_ns: origin_at(before)?,
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = start;
        None
    }
}

pub(crate) fn native_thread_id() -> Option<i32> {
    #[cfg(target_os = "linux")]
    {
        Some(nix::unistd::gettid().as_raw())
    }
    #[cfg(not(target_os = "linux"))]
    None
}

#[derive(Clone, Serialize)]
pub(crate) struct Sample {
    subject: u8,
    connection: u64,
    request_id: u64,
    inbound_thread_id: Option<i32>,
    inbound_us: u64,
    enqueue_started_us: Option<u64>,
    enqueue_finished_us: Option<u64>,
    actor_started_us: Option<u64>,
    dispatch_finished_us: Option<u64>,
    outbound_ready_us: Option<u64>,
    outbound_dequeued_us: Option<u64>,
    write_finished_us: Option<u64>,
    execution: Option<ExecutionReport>,
    actor_work: Vec<Work>,
}

/// Synchronous work on one actor thread; excludes other flights' wait time.
#[derive(Clone, Serialize)]
struct Work {
    phase: &'static str,
    thread_id: Option<i32>,
    started_us: u64,
    finished_us: u64,
    thread_cpu_us: Option<u64>,
}

pub(crate) struct WorkStart {
    wall: Instant,
    cpu: Option<std::time::Duration>,
    owner: std::thread::ThreadId,
    native_owner: Option<i32>,
}

impl WorkStart {
    fn now() -> Self {
        Self {
            wall: Instant::now(),
            cpu: thread_cpu(),
            owner: std::thread::current().id(),
            native_owner: native_thread_id(),
        }
    }
}

fn thread_cpu() -> Option<std::time::Duration> {
    #[cfg(unix)]
    {
        let time = nix::time::clock_gettime(nix::time::ClockId::CLOCK_THREAD_CPUTIME_ID)
            .expect("diagnostic thread CPU clock unavailable");
        Some(std::time::Duration::new(
            time.tv_sec().try_into().unwrap(),
            time.tv_nsec().try_into().unwrap(),
        ))
    }
    #[cfg(not(unix))]
    None
}

#[derive(Clone, Copy)]
pub(crate) enum Stage {
    EnqueueStarted,
    EnqueueFinished,
    ActorStarted,
    DispatchFinished,
    OutboundReady,
    OutboundDequeued,
    WriteFinished,
}

#[derive(Deserialize)]
struct Envelope {
    id: Option<u64>,
}

impl RequestTrace {
    /// Enable once after fixture setup, before the unchanged shared arrival clock.
    /// A full trace exposes its dropped count rather than growing or evicting samples.
    pub(crate) fn enable(&self, start: Instant, capacity: usize) {
        assert!((1..=4096).contains(&capacity));
        let mut state = self.0.state.lock().expect("request trace poisoned");
        assert!(state.is_none(), "request trace already enabled");
        *state = Some(State {
            start,
            capacity,
            snapshot: Snapshot {
                dropped: 0,
                parse_failed: 0,
                linux_clock_anchor: linux_clock_anchor(start),
                samples: Vec::with_capacity(capacity),
            },
        });
        // Enable only after constructing the state. It is never disabled or
        // replaced, so disabled fixture paths need no trace mutex or parsing.
        self.0.enabled.store(true, Ordering::Release);
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        self.0
            .state
            .lock()
            .expect("request trace poisoned")
            .as_ref()
            .map_or_else(Snapshot::default, |state| state.snapshot.clone())
    }

    /// Parse only the envelope identity; unknown fields are skipped without copying bodies.
    pub(crate) fn request_id(&self, text: &str) -> Option<u64> {
        if !self.0.enabled.load(Ordering::Acquire) {
            return None;
        }
        match serde_json::from_str::<Envelope>(text) {
            Ok(envelope) => envelope.id,
            Err(_) => {
                let mut locked = self.0.state.lock().expect("request trace poisoned");
                if let Some(state) = locked.as_mut() {
                    state.snapshot.parse_failed = state.snapshot.parse_failed.saturating_add(1);
                }
                None
            }
        }
    }

    pub(crate) fn inbound(&self, subject: u8, connection: u64, id: u64, at: Instant) {
        if !self.0.enabled.load(Ordering::Acquire) {
            return;
        }
        let mut locked = self.0.state.lock().expect("request trace poisoned");
        let Some(state) = locked.as_mut() else {
            return;
        };
        if state.snapshot.samples.len() == state.capacity {
            state.snapshot.dropped = state.snapshot.dropped.saturating_add(1);
            return;
        }
        state.snapshot.samples.push(Sample {
            subject,
            connection,
            request_id: id,
            inbound_thread_id: native_thread_id(),
            inbound_us: micros(state.start, at),
            enqueue_started_us: None,
            enqueue_finished_us: None,
            actor_started_us: None,
            dispatch_finished_us: None,
            outbound_ready_us: None,
            outbound_dequeued_us: None,
            write_finished_us: None,
            execution: None,
            actor_work: Vec::with_capacity(24),
        });
    }

    pub(crate) fn start_work(&self) -> Option<WorkStart> {
        if !self.0.enabled.load(Ordering::Acquire) {
            return None;
        }
        SUBPHASES.with(|phases| *phases.borrow_mut() = Some(Vec::with_capacity(8)));
        Some(WorkStart::now())
    }

    pub(crate) fn finish_work(
        &self,
        subject: u8,
        connection: u64,
        id: u64,
        phase: &'static str,
        started: Option<WorkStart>,
    ) {
        let Some(started) = started else {
            return;
        };
        let finished = Instant::now();
        let subphases = SUBPHASES.with(|phases| phases.borrow_mut().take().unwrap_or_default());
        assert_eq!(started.owner, std::thread::current().id());
        let cpu = thread_cpu().zip(started.cpu).map(|(finished, started)| {
            finished
                .checked_sub(started)
                .expect("thread CPU clock reversed")
        });
        let mut locked = self.0.state.lock().expect("request trace poisoned");
        let state = locked.as_mut().expect("enabled trace remains owned");
        let Some(sample) = state.snapshot.samples.iter_mut().find(|sample| {
            sample.subject == subject && sample.connection == connection && sample.request_id == id
        }) else {
            return;
        };
        assert!(
            sample.actor_work.len() + subphases.len() < 24,
            "synchronous actor phase capacity exceeded"
        );
        sample.actor_work.push(Work {
            phase,
            thread_id: started.native_owner,
            started_us: micros(state.start, started.wall),
            finished_us: micros(state.start, finished),
            thread_cpu_us: cpu.map(|cpu| u64::try_from(cpu.as_micros()).unwrap_or(u64::MAX)),
        });
        for SubphaseWork {
            name: phase,
            started,
            finished,
            cpu,
        } in subphases
        {
            assert_eq!(started.owner, std::thread::current().id());
            sample.actor_work.push(Work {
                phase,
                thread_id: started.native_owner,
                started_us: micros(state.start, started.wall),
                finished_us: micros(state.start, finished),
                thread_cpu_us: cpu.zip(started.cpu).map(|(end, begin)| {
                    u64::try_from(end.checked_sub(begin).unwrap().as_micros()).unwrap_or(u64::MAX)
                }),
            });
        }
    }

    pub(crate) fn record(
        &self,
        subject: u8,
        connection: u64,
        id: u64,
        stage: Stage,
        at: Instant,
        execution: Option<ExecutionReport>,
    ) {
        if !self.0.enabled.load(Ordering::Acquire) {
            return;
        }
        let mut locked = self.0.state.lock().expect("request trace poisoned");
        let Some(state) = locked.as_mut() else {
            return;
        };
        let elapsed = micros(state.start, at);
        let Some(sample) = state.snapshot.samples.iter_mut().find(|sample| {
            sample.subject == subject && sample.connection == connection && sample.request_id == id
        }) else {
            return;
        };
        let slot = match stage {
            Stage::EnqueueStarted => &mut sample.enqueue_started_us,
            Stage::EnqueueFinished => &mut sample.enqueue_finished_us,
            Stage::ActorStarted => &mut sample.actor_started_us,
            Stage::DispatchFinished => &mut sample.dispatch_finished_us,
            Stage::OutboundReady => &mut sample.outbound_ready_us,
            Stage::OutboundDequeued => &mut sample.outbound_dequeued_us,
            Stage::WriteFinished => &mut sample.write_finished_us,
        };
        // Rejected requests may produce an additional snapshot. Retain the first receipt.
        slot.get_or_insert(elapsed);
        if execution.is_some() {
            sample.execution = execution;
        }
    }
}

fn micros(start: Instant, at: Instant) -> u64 {
    u64::try_from(at.saturating_duration_since(start).as_micros()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[cfg(target_os = "linux")]
    #[test]
    fn clock_anchor_brackets_past_and_future_origins_and_records_native_threads() {
        fn monotonic_ns() -> u64 {
            let now = nix::time::clock_gettime(nix::time::ClockId::CLOCK_MONOTONIC).unwrap();
            std::time::Duration::new(
                now.tv_sec().try_into().unwrap(),
                now.tv_nsec().try_into().unwrap(),
            )
            .as_nanos()
            .try_into()
            .unwrap()
        }
        for future in [false, true] {
            let before = monotonic_ns();
            let start = Instant::now();
            let after = monotonic_ns();
            let offset_ns = before.min(1_000_000);
            let offset = Duration::from_nanos(offset_ns);
            let origin = if future {
                start + offset
            } else {
                start - offset
            };
            let shift = |clock: u64| {
                if future {
                    clock + offset_ns
                } else {
                    clock - offset_ns
                }
            };
            let anchor = linux_clock_anchor(origin).unwrap();
            assert!(anchor.start_lower_ns <= anchor.start_upper_ns);
            assert!(anchor.start_lower_ns <= shift(after));
            assert!(anchor.start_upper_ns >= shift(before));
        }
        let trace = RequestTrace::default();
        let start = Instant::now();
        trace.enable(start, 1);
        trace.inbound(1, 3, 7, start);
        let work = trace.start_work();
        trace.finish_work(1, 3, 7, "parse", work);
        let snapshot = trace.snapshot();
        assert!(snapshot.linux_clock_anchor.is_some());
        assert_eq!(snapshot.samples[0].inbound_thread_id, native_thread_id());
        assert_eq!(
            snapshot.samples[0].actor_work[0].thread_id,
            native_thread_id()
        );
    }

    #[test]
    fn synchronous_work_keeps_phase_identity_and_wait_time_separate_from_thread_cpu() {
        let trace = RequestTrace::default();
        assert!(trace.start_work().is_none());
        let start = Instant::now();
        trace.enable(start, 1);
        trace.inbound(1, 3, 7, start);
        let work = trace.start_work();
        std::thread::sleep(Duration::from_millis(3));
        trace.finish_work(1, 3, 7, "parse", work);
        let snapshot = trace.snapshot();
        let work = &snapshot.samples[0].actor_work;
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].phase, "parse");
        assert!(work[0].finished_us >= work[0].started_us);
        #[cfg(unix)]
        assert!(work[0].thread_cpu_us.is_some());
        assert!(snapshot.samples[0].dispatch_finished_us.is_none());
    }

    #[test]
    fn subphases_finish_on_early_return_and_do_not_leak_into_the_next_work() {
        fn refused_read() -> Result<(), ()> {
            let _phase = subphase("event_read_begin");
            Err(())?;
            Ok(())
        }

        assert!(refused_read().is_err());
        let trace = RequestTrace::default();
        let start = Instant::now();
        trace.enable(start, 1);
        trace.inbound(1, 3, 7, start);
        let work = trace.start_work();
        assert!(refused_read().is_err());
        trace.finish_work(1, 3, 7, "prepare", work);
        let work = trace.start_work();
        trace.finish_work(1, 3, 7, "finish", work);
        let snapshot = trace.snapshot();
        let phases: Vec<_> = snapshot.samples[0]
            .actor_work
            .iter()
            .map(|work| work.phase)
            .collect();
        assert_eq!(phases, ["prepare", "event_read_begin", "finish"]);
        assert!(refused_read().is_err());
        let work = trace.start_work();
        trace.finish_work(1, 3, 7, "finish", work);
        assert_eq!(trace.snapshot().samples[0].actor_work.len(), 4);
    }

    #[test]
    fn trace_is_opt_in_bounded_and_keeps_connections_separate() {
        let trace = RequestTrace::default();
        let start = Instant::now();
        trace.inbound(1, 10, 7, start);
        assert!(trace.snapshot().samples.is_empty());
        trace.enable(start, 2);
        trace.inbound(1, 10, 7, start);
        trace.inbound(1, 11, 7, start + Duration::from_micros(2));
        trace.inbound(2, 12, 7, start);
        let shared = trace.clone();
        shared.record(
            1,
            11,
            7,
            Stage::EnqueueStarted,
            start + Duration::from_micros(3),
            None,
        );
        // The sender can be preempted after committing its value; this finish
        // receipt is an upper bound and can follow ActorStarted.
        shared.record(
            1,
            11,
            7,
            Stage::ActorStarted,
            start + Duration::from_micros(8),
            None,
        );
        shared.record(
            1,
            11,
            7,
            Stage::EnqueueFinished,
            start + Duration::from_micros(9),
            None,
        );
        let snapshot = trace.snapshot();
        assert_eq!(snapshot.dropped, 1);
        assert_eq!(snapshot.samples.len(), 2);
        assert_eq!(snapshot.samples[0].actor_started_us, None);
        assert_eq!(snapshot.samples[1].actor_started_us, Some(8));
        assert_eq!(snapshot.samples[1].enqueue_started_us, Some(3));
        assert_eq!(snapshot.samples[1].enqueue_finished_us, Some(9));
        assert!(snapshot.samples[0].enqueue_started_us.is_none());
        assert_eq!(snapshot.samples[1].inbound_us, 2);
    }

    #[test]
    fn identity_scanning_never_retains_contents_and_reports_invalid_envelopes() {
        let trace = RequestTrace::default();
        // Disabled observations do not parse even malformed input.
        assert_eq!(trace.request_id("invalid"), None);
        assert_eq!(trace.snapshot().parse_failed, 0);
        trace.enable(Instant::now(), 1);
        assert_eq!(
            trace.request_id(r#"{"id":7,"value":"protected synthetic body"}"#),
            Some(7)
        );
        assert_eq!(trace.request_id(r#"{"kind":"snapshot","view":{}}"#), None);
        assert_eq!(trace.request_id(r#"{"id":7,"id":8}"#), None);
        assert_eq!(trace.snapshot().parse_failed, 1);
        assert!(
            !serde_json::to_string(&trace.snapshot())
                .unwrap()
                .contains("protected synthetic body")
        );
    }
}
