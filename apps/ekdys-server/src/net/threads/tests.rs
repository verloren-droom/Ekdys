//! Controlled thread lifecycles only: no sockets, TLS or connection leases.

use super::ConnectionThreads;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const OBSERVATION: Duration = Duration::from_secs(2);
const HELD_OBSERVATION: Duration = Duration::from_millis(50);
const LISTENER_PANIC: &str = "controlled listener failure";

#[derive(Clone, Copy)]
enum Completion {
    Return,
    Panic,
}

struct Worker {
    release: Sender<Completion>,
    ready: Receiver<()>,
    stopping: Receiver<bool>,
    ended: Receiver<()>,
    resource: Weak<()>,
}

impl Worker {
    fn spawn(shutdown: Arc<AtomicBool>) -> (JoinHandle<()>, Self) {
        let (release, gate) = mpsc::channel();
        let (started, ready) = mpsc::channel();
        let (observed, stopping) = mpsc::channel();
        let (finished, ended) = mpsc::channel();
        let resource = Arc::new(());
        let witness = Arc::downgrade(&resource);
        let owner = thread::spawn(move || {
            let _ = started.send(());
            let mut completion = None;
            while !shutdown.load(Ordering::Acquire) {
                match gate.recv_timeout(Duration::from_millis(5)) {
                    Ok(value) => {
                        completion = Some(value);
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            let _ = observed.send(shutdown.load(Ordering::Acquire));
            let completion = completion
                .or_else(|| gate.recv().ok())
                .unwrap_or(Completion::Return);
            // Release an actually owned value before publishing terminal
            // progress. The listener's join must additionally finish the thread.
            drop(resource);
            let _ = finished.send(());
            if matches!(completion, Completion::Panic) {
                panic!("controlled connection failure");
            }
        });
        (
            owner,
            Self {
                release,
                ready,
                stopping,
                ended,
                resource: witness,
            },
        )
    }

    fn release(&self, completion: Completion) {
        let _ = self.release.send(completion);
    }

    fn resource_released(&self) -> bool {
        self.resource.upgrade().is_none()
    }
}

#[derive(Clone, Copy)]
enum Scenario {
    ListenerPanic { connection_panics: bool },
    ReapFailure,
    FinishFailure,
    Normal,
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Returned(Result<(), &'static str>),
    ListenerPanic { original_payload: bool },
}

#[derive(Debug)]
struct ListenerEnd {
    outcome: Outcome,
    shutdown: bool,
    resources_released: bool,
}

#[derive(Debug)]
struct Journey {
    ready: [bool; 3],
    registered: Option<usize>,
    normal_reap: Option<(Result<(), &'static str>, usize, bool)>,
    normal_saw_shutdown: Option<bool>,
    first_saw_shutdown: Option<bool>,
    second_saw_shutdown: Option<bool>,
    shutdown_before_rescue: bool,
    waited_before_release: bool,
    waited_for_second: bool,
    second_resource_held: bool,
    worker_ends: [bool; 3],
    resources_released: bool,
    listener: thread::Result<ListenerEnd>,
}

fn reap_to_count(
    threads: &mut ConnectionThreads<'_>,
    remaining: usize,
) -> Result<(), &'static str> {
    let deadline = Instant::now() + OBSERVATION;
    loop {
        threads.reap_finished()?;
        if threads.len() <= remaining {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("test_reap_not_observed");
        }
        thread::yield_now();
    }
}

fn journey(scenario: Scenario) -> Journey {
    let shutdown = Arc::new(AtomicBool::new(false));
    let (normal_owner, normal) = Worker::spawn(shutdown.clone());
    let (first_owner, first) = Worker::spawn(shutdown.clone());
    let (second_owner, second) = Worker::spawn(shutdown.clone());
    let (advance, proceed) = mpsc::channel();
    let (registered, registration) = mpsc::channel();
    let (normal_reaped, normal_reap) = mpsc::channel();
    let (finished, completion) = mpsc::channel();
    let listener_shutdown = shutdown.clone();
    let resources = [
        normal.resource.clone(),
        first.resource.clone(),
        second.resource.clone(),
    ];
    let listener = thread::spawn(move || {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let mut threads = ConnectionThreads::new(&listener_shutdown);
            threads.push(first_owner);
            threads.push(second_owner);
            threads.push(normal_owner);
            let _ = registered.send(threads.len());
            let _ = proceed.recv();
            let result = reap_to_count(&mut threads, 2);
            let _ = normal_reaped.send((
                result,
                threads.len(),
                listener_shutdown.load(Ordering::Acquire),
            ));
            let _ = proceed.recv();
            match scenario {
                Scenario::ListenerPanic { .. } => panic!("{LISTENER_PANIC}"),
                Scenario::ReapFailure => {
                    let result = reap_to_count(&mut threads, 1);
                    // Preserve the first failure, but always finish the peers.
                    let finish = threads.finish();
                    result.and(finish)
                }
                Scenario::FinishFailure | Scenario::Normal => threads.finish(),
            }
        }));
        let outcome = match outcome {
            Ok(result) => Outcome::Returned(result),
            Err(payload) => Outcome::ListenerPanic {
                original_payload: payload
                    .downcast_ref::<String>()
                    .is_some_and(|value| value == LISTENER_PANIC)
                    || payload
                        .downcast_ref::<&str>()
                        .is_some_and(|value| *value == LISTENER_PANIC),
            },
        };
        let end = ListenerEnd {
            outcome,
            shutdown: listener_shutdown.load(Ordering::Acquire),
            resources_released: resources
                .iter()
                .all(|resource| resource.upgrade().is_none()),
        };
        let _ = finished.send(());
        end
    });

    // Save observations instead of asserting while test-owned workers are held.
    let ready =
        [&normal, &first, &second].map(|worker| worker.ready.recv_timeout(OBSERVATION).is_ok());
    let registered = registration.recv_timeout(OBSERVATION).ok();
    normal.release(Completion::Return);
    let normal_ended = normal.ended.recv_timeout(OBSERVATION).is_ok();
    let normal_saw_shutdown = normal.stopping.recv_timeout(OBSERVATION).ok();
    let _ = advance.send(());
    let normal_reap = normal_reap.recv_timeout(OBSERVATION).ok();

    let reaping_failure = matches!(scenario, Scenario::ReapFailure);
    let mut first_ended = false;
    let mut first_saw_shutdown = None;
    if reaping_failure {
        first.release(Completion::Panic);
        first_ended = first.ended.recv_timeout(OBSERVATION).is_ok();
        first_saw_shutdown = first.stopping.recv_timeout(OBSERVATION).ok();
    }
    let _ = advance.send(());
    if !reaping_failure {
        first_saw_shutdown = first.stopping.recv_timeout(OBSERVATION).ok();
    }
    let second_saw_shutdown = second.stopping.recv_timeout(OBSERVATION).ok();
    let shutdown_before_rescue = shutdown.load(Ordering::Acquire);
    let waited_before_release = matches!(
        completion.recv_timeout(HELD_OBSERVATION),
        Err(RecvTimeoutError::Timeout)
    );

    // Rescue even a red implementation that already detached its handles.
    // Its worker terminal notices prove resource release, not a missing join.
    shutdown.store(true, Ordering::Release);
    if !reaping_failure {
        first.release(
            if matches!(
                scenario,
                Scenario::ListenerPanic {
                    connection_panics: true
                } | Scenario::FinishFailure
            ) {
                Completion::Panic
            } else {
                Completion::Return
            },
        );
        first_ended = first.ended.recv_timeout(OBSERVATION).is_ok();
    }
    let waited_for_second = matches!(
        completion.recv_timeout(HELD_OBSERVATION),
        Err(RecvTimeoutError::Timeout)
    );
    let second_resource_held = !second.resource_released();
    second.release(Completion::Return);
    let second_ended = second.ended.recv_timeout(OBSERVATION).is_ok();
    // Drop every remaining gate before joining the listener, including on an
    // unexpected observation. Disconnection also rescues a worker's gate wait.
    drop(advance);
    let resources_released = [&normal, &first, &second]
        .iter()
        .all(|worker| worker.resource_released());
    drop(normal);
    drop(first);
    drop(second);
    let listener = listener.join();
    Journey {
        ready,
        registered,
        normal_reap,
        normal_saw_shutdown,
        first_saw_shutdown,
        second_saw_shutdown,
        shutdown_before_rescue,
        waited_before_release,
        waited_for_second,
        second_resource_held,
        worker_ends: [normal_ended, first_ended, second_ended],
        resources_released,
        listener,
    }
}

fn assert_recovered() {
    let run = journey(Scenario::Normal);
    assert_completed(&run, false);
    assert_eq!(run.first_saw_shutdown, Some(true), "{run:?}");
    assert_eq!(run.listener.unwrap().outcome, Outcome::Returned(Ok(())));
}

fn assert_completed(run: &Journey, reaping_failure: bool) {
    assert_eq!(run.ready, [true; 3], "{run:?}");
    assert_eq!(run.registered, Some(3), "{run:?}");
    assert_eq!(run.normal_reap, Some((Ok(()), 2, false)), "{run:?}");
    assert_eq!(run.normal_saw_shutdown, Some(false), "{run:?}");
    assert_eq!(run.first_saw_shutdown, Some(!reaping_failure), "{run:?}");
    assert_eq!(run.second_saw_shutdown, Some(true), "{run:?}");
    assert!(run.shutdown_before_rescue, "{run:?}");
    assert!(run.waited_before_release, "{run:?}");
    assert!(run.waited_for_second, "{run:?}");
    assert!(run.second_resource_held, "{run:?}");
    assert_eq!(run.worker_ends, [true; 3], "{run:?}");
    assert!(run.resources_released, "{run:?}");
    let end = run.listener.as_ref().unwrap();
    assert!(end.shutdown, "{run:?}");
    assert!(end.resources_released, "{run:?}");
}

#[test]
fn listener_unwind_stops_and_joins_connections_before_preserving_failure_then_new_run_recovers() {
    for connection_panics in [false, true] {
        let run = journey(Scenario::ListenerPanic { connection_panics });
        assert_completed(&run, false);
        assert_eq!(
            run.listener.unwrap().outcome,
            Outcome::ListenerPanic {
                original_payload: true
            }
        );
        assert_recovered();
    }
}

#[test]
fn connection_failures_stop_and_join_remaining_owners_before_new_run_recovers() {
    for scenario in [Scenario::ReapFailure, Scenario::FinishFailure] {
        let run = journey(scenario);
        assert_completed(&run, matches!(scenario, Scenario::ReapFailure));
        assert_eq!(
            run.listener.unwrap().outcome,
            Outcome::Returned(Err("network_owner_failed"))
        );
        assert_recovered();
    }
}
