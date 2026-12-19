use super::*;
use std::{
    sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

#[test]
fn large_policy_allocates_on_enqueue_not_creation_or_reservation() {
    let metrics = QueueMetrics::default();
    let (sender, receiver) = bounded(u32::MAX as usize, metrics.clone());
    let permit = sender.try_reserve().unwrap();
    assert_eq!(receiver.0.state.lock().unwrap().values.capacity(), 0);
    permit.send([42; 128]).unwrap();
    assert_eq!(metrics.snapshot().depth, 1);
    assert_eq!(receiver.try_recv(), Ok([42; 128]));
    assert_eq!(metrics.snapshot().depth, 0);
}

#[test]
fn producer_capacity_wait_keeps_reservations_and_wakes_on_consumption_or_disconnect() {
    for disconnect in [false, true] {
        let metrics = QueueMetrics::default();
        let (sender, receiver) = bounded(2, metrics.clone());
        sender.try_send(1).unwrap();
        let reserved = sender.try_reserve().unwrap();
        assert_eq!(
            sender.wait_for_capacity(2, Duration::ZERO),
            Err(TrySendError::Full(()))
        );
        let waiting = sender.clone();
        let (finished, result) = mpsc::sync_channel(1);
        let owner = thread::spawn(move || {
            finished
                .send(waiting.wait_for_capacity(2, Duration::from_secs(10)))
                .unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(1);
        while sender.0.state.lock().unwrap().space_waiters == 0 {
            assert!(Instant::now() < deadline, "producer never entered wait");
            thread::yield_now();
        }
        drop(reserved);
        // Releasing a reservation alone leaves one occupied slot.
        assert_eq!(
            sender.wait_for_capacity(2, Duration::ZERO),
            Err(TrySendError::Full(()))
        );
        if disconnect {
            drop(receiver);
        } else {
            assert_eq!(receiver.try_recv(), Ok(1));
            assert_eq!(result.recv_timeout(Duration::from_secs(1)).unwrap(), Ok(()));
            owner.join().unwrap();
            assert_eq!(metrics.snapshot().full, 0);
            continue;
        }
        assert_eq!(
            result.recv_timeout(Duration::from_secs(1)).unwrap(),
            Err(TrySendError::Disconnected(()))
        );
        owner.join().unwrap();
        assert_eq!(sender.0.state.lock().unwrap().space_waiters, 0);
        assert_eq!(metrics.snapshot().full, 0);
        assert_eq!(metrics.snapshot().active_queues, 0);
    }
}

#[test]
fn capacity_wait_timeout_and_reservation_release_leave_no_stale_waiter() {
    let (sender, receiver) = bounded(1, QueueMetrics::default());
    let permit = sender.try_reserve().unwrap();
    for timeout in [Duration::ZERO, Duration::from_millis(1)] {
        assert_eq!(
            sender.wait_for_capacity(1, timeout),
            Err(TrySendError::Full(()))
        );
        assert_eq!(sender.0.state.lock().unwrap().space_waiters, 0);
    }
    let waiting = sender.clone();
    let (finished, result) = mpsc::sync_channel(1);
    let owner = thread::spawn(move || {
        finished
            .send(waiting.wait_for_capacity(1, Duration::from_secs(10)))
            .unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(1);
    while sender.0.state.lock().unwrap().space_waiters == 0 {
        assert!(Instant::now() < deadline, "producer never entered wait");
        thread::yield_now();
    }
    drop(permit);
    assert_eq!(result.recv_timeout(Duration::from_secs(1)).unwrap(), Ok(()));
    owner.join().unwrap();
    assert_eq!(sender.0.state.lock().unwrap().space_waiters, 0);
    sender.try_send(7).unwrap();
    assert_eq!(receiver.try_recv(), Ok(7));
}

#[test]
fn reservations_bound_all_senders_release_unused_slots_and_keep_sender_lifetime() {
    let metrics = QueueMetrics::default();
    let (sender, receiver) = bounded(2, metrics.clone());
    let first = sender.try_reserve().unwrap();
    let second = sender.try_reserve().unwrap();
    assert!(matches!(sender.try_reserve(), Err(TrySendError::Full(()))));
    assert_eq!(metrics.snapshot().full, 0); // No payload was offered.
    assert_eq!(sender.try_send(9), Err(TrySendError::Full(9)));
    assert_eq!(metrics.snapshot().full, 1); // Existing failed-send accounting remains.
    drop(first);
    sender.try_send(1).unwrap();
    drop(sender);
    assert_eq!(receiver.try_recv(), Ok(1));
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));
    second.send(2).unwrap();
    assert_eq!(receiver.try_recv(), Ok(2));
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(receiver.0.state.lock().unwrap().reserved, 0);
    drop(receiver);
    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.enqueued, snapshot.dequeued + snapshot.discarded);
    assert_eq!(snapshot.active_queues, 0);
}

#[test]
fn reserved_send_after_receiver_shutdown_returns_the_payload_and_releases_every_slot() {
    let (sender, receiver) = bounded(2, QueueMetrics::default());
    let first = sender.try_reserve().unwrap();
    let second = sender.try_reserve().unwrap();
    drop(receiver);
    assert_eq!(first.send(7), Err(TrySendError::Disconnected(7)));
    drop(second);
    assert_eq!(sender.0.state.lock().unwrap().reserved, 0);
    assert!(matches!(
        sender.try_reserve(),
        Err(TrySendError::Disconnected(()))
    ));
}

#[test]
fn fifo_full_and_exact_transient_peak() {
    let metrics = QueueMetrics::default();
    let (sender, receiver) = bounded(2, metrics.clone());
    sender.try_send(1).unwrap();
    sender.try_send(2).unwrap();
    assert_eq!(sender.try_send(3), Err(TrySendError::Full(3)));
    assert_eq!(receiver.try_recv(), Ok(1));
    sender.try_send(3).unwrap();
    assert_eq!(receiver.try_iter().collect::<Vec<_>>(), vec![2, 3]);
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));
    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.wait.count, 3);
    assert!(snapshot.wait.total_us >= snapshot.wait.max_us);
    assert_eq!(
        snapshot,
        Snapshot {
            peak_depth: 2,
            peak_queue_depth: 2,
            full: 1,
            enqueued: 3,
            dequeued: 3,
            active_queues: 1,
            wait: snapshot.wait,
            ..Snapshot::default()
        }
    );
    drop(receiver);
    assert_eq!(metrics.snapshot().active_queues, 0);
}

#[test]
fn receiver_drop_reclaims_values_and_rejects_new_work() {
    let metrics = QueueMetrics::default();
    let (sender, receiver) = bounded(2, metrics.clone());
    sender.try_send(1).unwrap();
    sender.try_send(2).unwrap();
    drop(receiver);
    assert_eq!(sender.try_send(3), Err(TrySendError::Disconnected(3)));
    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.depth, 0);
    assert_eq!(snapshot.active_queues, 0);
    assert_eq!(snapshot.discarded, 2);
    assert_eq!(snapshot.full, 0);
    assert_eq!(snapshot.enqueued, 2);
    assert_eq!(snapshot.dequeued, 0);
    assert_eq!(snapshot.wait, Timing::default());
}

#[test]
fn timeout_clone_and_last_sender_disconnect_preserve_buffered_work() {
    let metrics = QueueMetrics::default();
    let (sender, receiver) = bounded(2, metrics);
    assert_eq!(
        receiver.recv_timeout(Duration::from_millis(1)),
        Err(RecvTimeoutError::Timeout)
    );
    let last = sender.clone();
    drop(sender);
    last.try_send(7).unwrap();
    drop(last);
    assert_eq!(receiver.recv_timeout(Duration::from_secs(1)), Ok(7));
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(1)),
        Err(RecvTimeoutError::Disconnected)
    );
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Disconnected));
}

#[test]
fn last_sender_drop_wakes_waiting_consumer() {
    let (sender, receiver) = bounded::<u8>(2, QueueMetrics::default());
    let (ready, waiting) = mpsc::sync_channel(1);
    let (completed, result) = mpsc::sync_channel(1);
    let owner = thread::spawn(move || {
        ready.send(()).unwrap();
        let received = receiver.recv_timeout(Duration::from_secs(10));
        let _ = completed.send(received);
    });
    waiting.recv_timeout(Duration::from_secs(1)).unwrap();
    // Let the consumer enter its wait before disconnecting. The external
    // completion deadline is shorter than the receive timeout, so returning
    // Disconnected after the ten-second timeout cannot satisfy this test.
    thread::sleep(Duration::from_millis(25));
    drop(sender);
    assert_eq!(
        result.recv_timeout(Duration::from_secs(1)),
        Ok(Err(RecvTimeoutError::Disconnected)),
        "last sender must notify the waiting consumer before its receive timeout"
    );
    owner.join().unwrap();
}

#[cfg(all(feature = "sqlcipher", unix))]
#[test]
fn completion_wakes_coalesce_without_consuming_commands_or_sender_authority() {
    #[derive(Debug, PartialEq)]
    struct Command(u8);

    let metrics = QueueMetrics::default();
    let (sender, receiver) = bounded(1, metrics.clone());
    let wake = receiver.wake_handle();
    let other_wake = wake.clone();
    assert_eq!(receiver.0.state.lock().unwrap().senders, 1);
    sender.try_send(Command(7)).unwrap();
    let queued = metrics.snapshot();
    wake.wake();
    other_wake.wake();
    assert_eq!(
        receiver.recv_timeout(Duration::ZERO),
        Err(RecvTimeoutError::Timeout)
    );
    assert_eq!(
        metrics.snapshot(),
        queued,
        "wake must not mutate queue metrics"
    );
    assert!(
        !receiver.wait_for_wake(Duration::ZERO),
        "wake flag is consumed once"
    );
    assert_eq!(receiver.recv_timeout(Duration::ZERO), Ok(Command(7)));
    drop(sender);
    assert_eq!(
        receiver.recv_timeout(Duration::ZERO),
        Err(RecvTimeoutError::Disconnected),
        "retained wake handles must not keep the sender side connected"
    );
    drop(receiver);
    let closed = metrics.snapshot();
    wake.wake();
    drop(other_wake);
    drop(wake);
    assert_eq!(metrics.snapshot(), closed);
    assert_eq!(closed.active_queues, 0);
    assert_eq!(closed.depth, 0);
    assert_eq!(closed.enqueued, 1);
    assert_eq!(closed.dequeued, 1);
}

#[cfg(all(feature = "sqlcipher", unix))]
#[test]
fn completion_wake_interrupts_receive_without_waiting_for_its_timeout() {
    let (sender, receiver) = bounded::<u8>(1, QueueMetrics::default());
    let wake = receiver.wake_handle();
    let (ready, waiting) = mpsc::sync_channel(1);
    let (completed, result) = mpsc::sync_channel(1);
    let owner = thread::spawn(move || {
        ready.send(()).unwrap();
        let received = receiver.recv_timeout(Duration::from_secs(10));
        let _ = completed.send(received);
    });
    waiting.recv_timeout(Duration::from_secs(1)).unwrap();
    // Both a wake before the wait and a wake during it must interrupt receive.
    wake.wake();
    let received = result.recv_timeout(Duration::from_secs(1));
    owner.join().unwrap();
    assert_eq!(received, Ok(Err(RecvTimeoutError::Timeout)));
    drop(sender);
}

#[cfg(all(feature = "sqlcipher", unix))]
#[test]
fn completion_only_wait_ignores_queued_commands_and_disconnect_notifications() {
    let metrics = QueueMetrics::default();
    let (sender, receiver) = bounded(1, metrics.clone());
    let wake = receiver.wake_handle();
    sender.try_send(7).unwrap();
    let queued = metrics.snapshot();
    let (ready, waiting) = mpsc::sync_channel(1);
    let (completed, result) = mpsc::sync_channel(1);
    let owner = thread::spawn(move || {
        ready.send(()).unwrap();
        let woke = receiver.wait_for_wake(Duration::from_secs(10));
        let untouched = receiver.try_recv();
        let _ = completed.send((woke, untouched));
    });
    waiting.recv_timeout(Duration::from_secs(1)).unwrap();
    drop(sender);
    let early = result.recv_timeout(Duration::from_millis(25));
    let before_wake = metrics.snapshot();
    wake.wake();
    let received = if early.is_ok() {
        early
    } else {
        result.recv_timeout(Duration::from_secs(1))
    };
    owner.join().unwrap();
    assert_eq!(before_wake, queued, "waiting must not dequeue blocked work");
    assert_eq!(received, Ok((true, Ok(7))));
    assert_eq!(metrics.snapshot().dequeued, 1);
}

#[test]
fn shared_metrics_count_every_live_owner_and_retains_lifetime_peaks() {
    let metrics = QueueMetrics::default();
    let mut queues = Vec::new();
    for _ in 0..3 {
        let (sender, receiver) = bounded(8, metrics.clone());
        for value in 0..8 {
            sender.try_send(value).unwrap();
        }
        queues.push((sender, receiver));
    }
    // A closing owner still owns its queued values until its receiver drops.
    // Two subjects do not imply that a connection group is limited to 16 values.
    let full = metrics.snapshot();
    assert_eq!(full.depth, 24);
    assert_eq!(full.peak_depth, 24);
    assert_eq!(full.peak_queue_depth, 8);
    assert_eq!(full.active_queues, 3);
    drop(queues);
    let released = metrics.snapshot();
    assert_eq!(released.depth, 0);
    assert_eq!(released.active_queues, 0);
    assert_eq!(released.discarded, 24);
    assert_eq!(released.peak_depth, 24);
    assert_eq!(released.wait, Timing::default());
}

#[test]
fn concurrent_producers_and_consumer_keep_exact_accounting() {
    let metrics = QueueMetrics::default();
    let (sender, receiver) = bounded(7, metrics.clone());
    let barrier = Arc::new(Barrier::new(5));
    let mut owners = Vec::new();
    for producer in 0..4 {
        let sender = sender.clone();
        let barrier = barrier.clone();
        owners.push(thread::spawn(move || {
            barrier.wait();
            let mut accepted = 0;
            for index in 0..1_000 {
                match sender.try_send((producer, index)) {
                    Ok(()) => accepted += 1,
                    Err(TrySendError::Full(_)) => {}
                    Err(TrySendError::Disconnected(_)) => panic!("consumer disappeared"),
                }
            }
            accepted
        }));
    }
    drop(sender);
    let reader = thread::spawn(move || {
        barrier.wait();
        let mut values = Vec::new();
        loop {
            match receiver.recv_timeout(Duration::from_secs(1)) {
                Ok(value) => values.push(value),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => panic!("producer stalled"),
            }
        }
        values
    });
    let accepted = owners
        .into_iter()
        .map(|owner| owner.join().unwrap())
        .sum::<u64>();
    let mut values = reader.join().unwrap();
    assert_eq!(values.len() as u64, accepted);
    values.sort_unstable();
    values.dedup();
    assert_eq!(values.len() as u64, accepted);
    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.enqueued, accepted);
    assert_eq!(snapshot.dequeued, accepted);
    assert_eq!(snapshot.wait.count, snapshot.dequeued);
    assert!(snapshot.wait.total_us >= snapshot.wait.max_us);
    assert_eq!(snapshot.full, 4_000 - accepted);
    assert_eq!(snapshot.depth, 0);
    assert_eq!(snapshot.discarded, 0);
    assert_eq!(snapshot.active_queues, 0);
    assert!(snapshot.peak_depth <= 7);
    assert_eq!(snapshot.peak_depth, snapshot.peak_queue_depth);
}

#[test]
fn discarded_payload_destructors_run_outside_queue_and_metrics_locks() {
    struct Payload {
        sender: Sender<Payload>,
        metrics: QueueMetrics,
        dropped: Arc<AtomicUsize>,
    }
    impl Drop for Payload {
        fn drop(&mut self) {
            assert!(self.sender.0.state.try_lock().is_ok());
            assert_eq!(self.metrics.snapshot().depth, 0);
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
    let metrics = QueueMetrics::default();
    let (sender, receiver) = bounded(1, metrics.clone());
    let dropped = Arc::new(AtomicUsize::new(0));
    assert!(
        sender
            .try_send(Payload {
                sender: sender.clone(),
                metrics,
                dropped: dropped.clone(),
            })
            .is_ok()
    );
    drop(receiver);
    assert_eq!(dropped.load(Ordering::Relaxed), 1);
}

#[test]
fn delayed_consumer_disconnect_and_new_queue_preserve_wait_accounting_and_release_payloads() {
    #[derive(Debug)]
    struct Payload {
        id: u8,
        dropped: Arc<AtomicUsize>,
    }
    impl Drop for Payload {
        fn drop(&mut self) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
    let dropped = Arc::new(AtomicUsize::new(0));
    let payload = |id| Payload {
        id,
        dropped: dropped.clone(),
    };
    let metrics = QueueMetrics::default();
    let (sender, receiver) = bounded(2, metrics.clone());
    sender.try_send(payload(1)).unwrap();
    sender.try_send(payload(2)).unwrap();
    let rejected = match sender.try_send(payload(3)) {
        Err(TrySendError::Full(value)) => value,
        _ => panic!("full queue must return the caller's payload"),
    };
    let full = metrics.snapshot();
    assert_eq!(full.enqueued, 2);
    assert_eq!(full.full, 1);
    assert_eq!(full.wait, Timing::default());
    assert_eq!(dropped.load(Ordering::Relaxed), 0);

    // Delay consumption, without asserting a scheduler latency or exact duration.
    thread::sleep(Duration::from_millis(2));
    let first = receiver.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(first.id, 1);
    drop(first);
    let consumed = metrics.snapshot();
    assert_eq!(consumed.dequeued, 1);
    assert_eq!(consumed.wait.count, 1);
    assert!(consumed.wait.total_us > 0);
    assert_eq!(consumed.wait.max_us, consumed.wait.total_us);
    sender.try_send(rejected).unwrap();
    drop(receiver);
    let closed = metrics.snapshot();
    assert_eq!(closed.depth, 0);
    assert_eq!(closed.active_queues, 0);
    assert_eq!(closed.enqueued, 3);
    assert_eq!(closed.discarded, 2);
    assert_eq!(closed.wait, consumed.wait, "discard is not a wait sample");
    assert_eq!(dropped.load(Ordering::Relaxed), 3);
    let rejected = match sender.try_send(payload(4)) {
        Err(TrySendError::Disconnected(value)) => value,
        _ => panic!("disconnected queue must return the caller's payload"),
    };
    drop(rejected);
    drop(sender);
    assert_eq!(metrics.snapshot(), closed);

    let (fresh_sender, fresh_receiver) = bounded(1, metrics.clone());
    fresh_sender.try_send(payload(5)).unwrap();
    drop(fresh_sender);
    let recovered = fresh_receiver.try_recv().unwrap();
    assert_eq!(recovered.id, 5);
    drop(recovered);
    let continued = metrics.snapshot();
    assert_eq!(continued.enqueued, 4);
    assert_eq!(continued.dequeued, 2);
    assert_eq!(continued.wait.count, continued.dequeued);
    assert!(continued.wait.total_us >= consumed.wait.total_us);
    assert!(continued.wait.max_us >= consumed.wait.max_us);
    assert_eq!(continued.peak_depth, 2);
    assert_eq!(continued.peak_queue_depth, 2);
    assert_eq!(continued.discarded, 2);
    assert_eq!(continued.full, 1);
    assert_eq!(continued.depth, 0);
    assert_eq!(continued.active_queues, 1);
    assert_eq!(dropped.load(Ordering::Relaxed), 5);
    assert!(matches!(
        fresh_receiver.recv_timeout(Duration::from_secs(1)),
        Err(RecvTimeoutError::Disconnected)
    ));
    assert_eq!(metrics.snapshot().wait, continued.wait);
    drop(fresh_receiver);
    assert_eq!(metrics.snapshot().active_queues, 0);
    assert_eq!(metrics.snapshot().wait, continued.wait);
}

#[test]
#[should_panic(expected = "mailbox capacity must be positive")]
fn zero_capacity_is_rejected() {
    let _ = bounded::<u8>(0, QueueMetrics::default());
}

#[test]
fn large_capacity_allocates_only_for_messages_and_reservations_are_released() {
    let (sender, receiver) = bounded(u32::MAX as usize, QueueMetrics::default());
    let reservation = sender.try_reserve().unwrap();
    assert_eq!(sender.0.state.lock().unwrap().values.capacity(), 0);
    drop(reservation);
    sender.try_send(42).unwrap();
    assert_eq!(receiver.try_recv().unwrap(), 42);
    let state = sender.0.state.lock().unwrap();
    assert_eq!(state.reserved, 0);
    assert!(state.values.capacity() < 1024);
}
