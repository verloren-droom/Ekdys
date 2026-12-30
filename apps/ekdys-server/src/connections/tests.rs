//! Controlled worker lifetimes with no network or TLS dependencies.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc::{self, RecvTimeoutError},
};

const OBSERVE: Duration = Duration::from_secs(2);

#[test]
fn capacity_is_live_not_cumulative_and_reuses_an_idle_worker() {
    let (finished, events) = mpsc::channel();
    let held = Arc::new(());
    let stop_count = AtomicUsize::new(0);
    run(
        NonZeroU32::MIN,
        |lease: Arc<()>| {
            drop(lease);
            finished.send(thread::current().id()).unwrap();
        },
        || {
            stop_count.fetch_add(1, Ordering::Relaxed);
        },
        |submit| {
            submit(held.clone()).unwrap();
            let worker = events.recv_timeout(OBSERVE).unwrap();
            for _ in 0..512 {
                let deadline = Instant::now() + OBSERVE;
                while submit(held.clone()) == Err(Rejected::Full) {
                    assert!(Instant::now() < deadline);
                    thread::yield_now();
                }
                assert_eq!(events.recv_timeout(OBSERVE).unwrap(), worker);
                assert_eq!(Arc::strong_count(&held), 1);
            }
        },
    )
    .unwrap();
    assert_eq!(stop_count.load(Ordering::Relaxed), 1);
}

#[derive(Clone, Copy, Debug)]
enum End {
    Normal,
    ListenerPanic,
    WorkerPanic,
    BothPanic,
    PanicDuringShutdown,
}

fn journey(end: End) {
    let shutdown = Arc::new(AtomicBool::new(false));
    let owner = shutdown.clone();
    let (started, ready) = mpsc::channel();
    let (stopping, notices) = mpsc::channel();
    let (stopped, exit) = mpsc::channel();
    let (first, release_first) = mpsc::channel();
    let (second, release_second) = mpsc::channel();
    let (advance, proceed) = mpsc::channel();
    let resource = Arc::new(());
    let witness = Arc::downgrade(&resource);
    let listener = thread::spawn(move || {
        let result = catch_unwind(AssertUnwindSafe(|| {
            run(
                NonZeroU32::new(2).unwrap(),
                |(index, release, lease): (usize, mpsc::Receiver<()>, Arc<()>)| {
                    started.send(index).unwrap();
                    if index == 0 && matches!(end, End::WorkerPanic) {
                        release.recv_timeout(OBSERVE).unwrap();
                        panic!("connection failed");
                    }
                    let until = Instant::now() + OBSERVE;
                    while !owner.load(Ordering::Acquire) && Instant::now() < until {
                        thread::yield_now();
                    }
                    stopping
                        .send((index, owner.load(Ordering::Acquire)))
                        .unwrap();
                    let _ = release.recv_timeout(OBSERVE);
                    drop(lease);
                    if index == 0 && matches!(end, End::BothPanic | End::PanicDuringShutdown) {
                        panic!("connection failed during shutdown");
                    }
                },
                || owner.store(true, Ordering::Release),
                |submit| {
                    submit((0, release_first, resource.clone())).unwrap();
                    submit((1, release_second, resource.clone())).unwrap();
                    assert_eq!(
                        submit((2, mpsc::channel().1, resource.clone())),
                        Err(Rejected::Full)
                    );
                    assert_eq!(Arc::strong_count(&resource), 3);
                    drop(resource);
                    proceed.recv_timeout(OBSERVE).unwrap();
                    if matches!(end, End::ListenerPanic | End::BothPanic) {
                        panic!("listener failed");
                    }
                },
            )
        }));
        let _ = stopped.send(());
        result
    });
    let mut ids = [
        ready.recv_timeout(OBSERVE).unwrap(),
        ready.recv_timeout(OBSERVE).unwrap(),
    ];
    ids.sort();
    assert_eq!(ids, [0, 1]);
    if matches!(end, End::WorkerPanic) {
        first.send(()).unwrap();
        // A dying worker must wake the listener even before it returns.
        assert_eq!(notices.recv_timeout(OBSERVE).unwrap(), (1, true));
    }
    advance.send(()).unwrap();
    if !matches!(end, End::WorkerPanic) {
        for _ in 0..2 {
            assert!(notices.recv_timeout(OBSERVE).unwrap().1);
        }
        assert_eq!(
            exit.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        );
        first.send(()).unwrap();
    }
    assert!(shutdown.load(Ordering::Acquire));
    assert_eq!(
        exit.recv_timeout(Duration::from_millis(50)),
        Err(RecvTimeoutError::Timeout)
    );
    assert!(witness.upgrade().is_some());
    second.send(()).unwrap();
    let result = listener.join().unwrap();
    assert!(witness.upgrade().is_none());
    match end {
        End::ListenerPanic | End::BothPanic => {
            assert_eq!(
                result.unwrap_err().downcast_ref::<&str>(),
                Some(&"listener failed")
            );
        }
        End::Normal => assert_eq!(result.unwrap(), Ok(())),
        End::WorkerPanic | End::PanicDuringShutdown => {
            assert_eq!(result.unwrap(), Err("network_owner_failed"));
        }
    }
}

#[test]
fn unwind_stops_and_joins_connections_before_preserving_failure_then_new_run_recovers() {
    for mode in [
        End::ListenerPanic,
        End::BothPanic,
        End::WorkerPanic,
        End::PanicDuringShutdown,
    ] {
        journey(mode);
        journey(End::Normal);
    }
}

#[test]
fn max_configuration_never_allocates_a_slot_per_possible_connection() {
    let count = AtomicUsize::new(0);
    run(
        NonZeroU32::MAX,
        |()| {
            count.fetch_add(1, Ordering::Relaxed);
        },
        || {},
        |submit| submit(()).unwrap(),
    )
    .unwrap();
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

#[test]
fn fixed_rates_do_not_queue_bursts() {
    let mut rate_limit = RateLimit::new(std::num::NonZeroU32::new(2).unwrap());
    let now = rate_limit.start;
    assert!(rate_limit.allow(now));
    assert!(rate_limit.allow(now));
    assert!(!rate_limit.allow(now));
    assert!(!rate_limit.allow(now + Duration::from_secs(1) - Duration::from_nanos(1)));
    assert!(rate_limit.allow(now + Duration::from_secs(1)));
    assert!(rate_limit.allow(now + Duration::from_secs(1)));
    assert!(!rate_limit.allow(now + Duration::from_secs(1)));
    assert!(rate_limit.allow(now + Duration::from_secs(3)));
    assert!(rate_limit.allow(now + Duration::from_secs(3)));
    assert!(!rate_limit.allow(now + Duration::from_secs(3)));
}

#[test]
fn rate_rejections_keep_the_same_window_and_exact_expiry() {
    let window = Duration::from_secs(60);
    let mut rate = RateLimit::with_window(NonZeroU32::MIN, window);
    let start = rate.start;
    let tick = Duration::from_nanos(1);
    assert_eq!(rate.try_acquire(start), Ok(()));
    assert_eq!(rate.try_acquire(start), Err(window));
    assert_eq!(rate.try_acquire(start + window - tick), Err(tick));
    assert_eq!(rate.try_acquire(start + window), Ok(()));
    assert_eq!(rate.try_acquire(start + window + tick), Err(window - tick));
}

#[test]
fn failed_spawn_releases_capacity_and_shutdown_drops_unclaimed_handoffs_once() {
    let stops = AtomicUsize::new(0);
    let pool = Pool::new(NonZeroU32::MIN, || {
        stops.fetch_add(1, Ordering::Relaxed);
    });
    let lease = Arc::new(());
    assert_eq!(
        pool.submit(lease.clone(), |_| Err(std::io::Error::other("spawn"))),
        Err(Rejected::Spawn)
    );
    assert_eq!(pool.state.lock().unwrap().workers, 0);
    assert_eq!(Arc::strong_count(&lease), 1);
    {
        let mut state = pool.state.lock().unwrap();
        state.workers = 1;
        state.waiting = 1;
    }
    let no_spawn = |_| panic!("handoff must not create a worker");
    pool.submit(lease.clone(), no_spawn).unwrap();
    assert_eq!(pool.submit(lease.clone(), no_spawn), Err(Rejected::Full));
    assert_eq!(Arc::strong_count(&lease), 2);
    pool.close(false);
    pool.close(true);
    assert_eq!(pool.submit(lease.clone(), no_spawn), Err(Rejected::Stopped));
    assert_eq!(Arc::strong_count(&lease), 1);
    assert_eq!(stops.load(Ordering::Relaxed), 1);
    assert!(pool.state.lock().unwrap().failed);
}
