use super::*;
use crate::queue::{QueueMetrics, bounded};
use std::{sync::mpsc, thread, time::Instant};

fn registered<T>(queue: &Shared<T>) {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        if !queue.state.lock().unwrap().capacity_watchers.0.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "capacity waiter never registered"
        );
        thread::yield_now();
    }
}

#[test]
fn capacity_release_wakes_without_an_outbound_reply_and_reservation_is_still_required() {
    for reserve in [false, true] {
        let (input, commands) = bounded(1, QueueMetrics::default());
        let reserved = if reserve {
            Some(input.try_reserve().unwrap())
        } else {
            input.try_send(7).unwrap();
            None
        };
        let (output, replies) = bounded::<()>(8, QueueMetrics::default());
        let (finished, completion) = mpsc::sync_channel(1);
        thread::scope(|scope| {
            scope.spawn(|| {
                replies.wait_readable_or_capacity(&input, Duration::from_secs(5));
                finished.send(()).unwrap();
            });
            registered(&input.0);
            if reserve {
                drop(reserved);
            } else {
                assert_eq!(commands.try_recv(), Ok(7));
            }
            let completed = completion.recv_timeout(Duration::from_secs(1));
            // Rescue a missing capacity wake with the independent output source
            // before joining. A timeout still fails after every owner is joined.
            output.try_send(()).unwrap();
            assert_eq!(completed, Ok(()), "capacity change waited for the timer");
        });
        assert!(input.0.state.lock().unwrap().capacity_watchers.0.is_empty());
        assert!(
            replies
                .0
                .state
                .lock()
                .unwrap()
                .readable_watchers
                .0
                .is_empty()
        );
        let permit = input.try_reserve().unwrap();
        assert!(input.try_reserve().is_err());
        permit.send(9).unwrap();
        assert_eq!(commands.try_recv(), Ok(9));
        assert_eq!(replies.try_recv(), Ok(()));
    }
}

#[test]
fn output_and_either_queue_closing_wake_a_full_input_wait_then_fresh_queues_recover() {
    for source in 0..3 {
        let (input, commands) = bounded(1, QueueMetrics::default());
        input.try_send(1).unwrap();
        let (output, replies) = bounded(8, QueueMetrics::default());
        let (finished, completion) = mpsc::sync_channel(1);
        thread::scope(|scope| {
            scope.spawn(|| {
                replies.wait_readable_or_capacity(&input, Duration::from_secs(5));
                finished.send(()).unwrap();
            });
            registered(&input.0);
            let mut output = Some(output);
            let mut commands = Some(commands);
            match source {
                0 => output.as_ref().unwrap().try_send(2).unwrap(),
                1 => drop(output.take()),
                2 => drop(commands.take()),
                _ => unreachable!(),
            }
            let completed = completion.recv_timeout(Duration::from_secs(1));
            if let Some(output) = output {
                let _ = output.try_send(3);
            }
            assert_eq!(completed, Ok(()), "queue transition waited for the timer");
        });
        assert!(input.0.state.lock().unwrap().capacity_watchers.0.is_empty());
        assert!(
            replies
                .0
                .state
                .lock()
                .unwrap()
                .readable_watchers
                .0
                .is_empty()
        );
        let (fresh, receiver) = bounded(1, QueueMetrics::default());
        fresh.try_send(4).unwrap();
        assert_eq!(receiver.try_recv(), Ok(4));
    }
}

#[test]
fn signals_before_wait_are_retained_and_unwind_or_timeouts_remove_both_registrations() {
    let (input, commands) = bounded(1, QueueMetrics::default());
    let (_output, replies) = bounded::<()>(8, QueueMetrics::default());
    input.try_send(1).unwrap();
    let waiter = Arc::new(Waiter::default());
    {
        let mut state = input.0.state.lock().unwrap();
        state.capacity_watchers.register(&waiter);
    }
    let capacity = Registration::new(&input.0, &waiter, Interest::Capacity);
    assert_eq!(commands.try_recv(), Ok(1));
    assert!(*waiter.signalled.lock().unwrap());
    waiter.wait(Duration::from_secs(5));
    drop(capacity);

    input.try_send(2).unwrap();
    for _ in 0..16 {
        replies.wait_readable_or_capacity(&input, Duration::from_micros(1));
        assert!(input.0.state.lock().unwrap().capacity_watchers.0.is_empty());
        assert!(
            replies
                .0
                .state
                .lock()
                .unwrap()
                .readable_watchers
                .0
                .is_empty()
        );
    }
    let result = std::panic::catch_unwind(|| {
        let waiter = Arc::new(Waiter::default());
        input
            .0
            .state
            .lock()
            .unwrap()
            .capacity_watchers
            .register(&waiter);
        let _capacity = Registration::new(&input.0, &waiter, Interest::Capacity);
        replies
            .0
            .state
            .lock()
            .unwrap()
            .readable_watchers
            .register(&waiter);
        let _readable = Registration::new(&replies.0, &waiter, Interest::Readable);
        panic!("synthetic wait owner unwind");
    });
    assert!(result.is_err());
    assert!(input.0.state.lock().unwrap().capacity_watchers.0.is_empty());
    assert!(
        replies
            .0
            .state
            .lock()
            .unwrap()
            .readable_watchers
            .0
            .is_empty()
    );
    assert_eq!(commands.try_recv(), Ok(2));
    input.try_send(3).unwrap();
    assert_eq!(commands.try_recv(), Ok(3));
}
