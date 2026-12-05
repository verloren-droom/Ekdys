use super::*;
use std::{sync::mpsc, thread};

fn notification<T>(reader: &mut Notification<T>) -> io::Result<usize> {
    reader.acknowledge()
}

#[test]
fn notification_waits_for_publication_instead_of_waking_a_reader_into_the_queue_lock() {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    use std::sync::TryLockError;

    let metrics = QueueMetrics::default();
    let (sender, receiver, reader) = bounded_notified(
        8,
        metrics.clone(),
        Instant::now() + Duration::from_secs(10),
        || false,
    )
    .unwrap();
    let concurrent = sender.clone();
    // A real enqueue needs this metrics lock before publishing the value. Hold
    // it to expose an early socket signal without relying on a fast scheduler.
    let held_metrics = metrics.0.lock().unwrap();
    let producer = thread::spawn(move || concurrent.try_send(7));
    let deadline = Instant::now() + Duration::from_secs(2);
    let entered = loop {
        match sender.0.state.try_lock() {
            Err(TryLockError::WouldBlock) => break true,
            Err(TryLockError::Poisoned(_)) => break false,
            Ok(state) => drop(state),
        }
        if Instant::now() >= deadline {
            break false;
        }
        thread::yield_now();
    };
    let mut events = [PollFd::new(reader.as_fd(), PollFlags::POLLIN)];
    let before_publication = poll(&mut events, PollTimeout::from(1000_u16));
    // Release and join on both outcomes, including the old early-wake failure.
    drop(held_metrics);
    let accepted = producer.join().unwrap();
    let after_publication = poll(&mut events, PollTimeout::from(1000_u16));
    let notified = reader.acknowledge();
    let value = receiver.try_recv();
    drop(sender);
    let eof = reader.acknowledge();
    drop((receiver, reader));
    let final_metrics = metrics.snapshot();

    assert!(entered, "producer did not enter its publication");
    assert_eq!(
        before_publication.unwrap(),
        0,
        "reader woke before publication"
    );
    assert_eq!(accepted, Ok(()));
    assert_eq!(after_publication.unwrap(), 1);
    assert_eq!(notified.unwrap(), 1);
    assert_eq!(value, Ok(7));
    assert_eq!(eof.unwrap(), 0);
    assert_eq!(final_metrics.enqueued, 1);
    assert_eq!(final_metrics.dequeued, 1);
    assert_eq!(final_metrics.discarded, 0);
    assert_eq!(final_metrics.active_queues, 0);
}

#[test]
fn notification_failure_after_publication_closes_without_rolling_back_accepted_values() {
    let metrics = QueueMetrics::default();
    let (sender, receiver, reader) = bounded_notified(
        8,
        metrics.clone(),
        Instant::now() + Duration::from_secs(10),
        || false,
    )
    .unwrap();
    // Fail the actual writer while both owners remain alive. Peer read shutdown
    // can merely discard writes on some Unix platforms, so it is not a portable
    // signal-write fault. Dropping Notification would reject before publication.
    sender
        .0
        .state
        .lock()
        .unwrap()
        .notification
        .as_ref()
        .unwrap()
        .shutdown(std::net::Shutdown::Write)
        .unwrap();
    let accepted = sender.try_send("accepted result");
    let after_failure = metrics.snapshot();
    let rejected = sender.try_send("later result");
    let value = receiver.try_recv();
    let disconnected = receiver.try_recv();
    drop((sender, receiver, reader));

    let (fresh_sender, fresh_receiver, fresh_reader) = bounded_notified(
        8,
        metrics.clone(),
        Instant::now() + Duration::from_secs(10),
        || false,
    )
    .unwrap();
    fresh_sender.try_send("fresh result").unwrap();
    let fresh_notification = fresh_reader.acknowledge();
    let recovered = fresh_receiver.try_recv();
    drop((fresh_sender, fresh_receiver, fresh_reader));
    let released = metrics.snapshot();

    assert_eq!(accepted, Ok(()));
    assert_eq!(after_failure.enqueued, 1);
    assert_eq!(after_failure.dequeued, 0);
    assert_eq!(after_failure.depth, 1);
    assert_eq!(rejected, Err(TrySendError::Disconnected("later result")));
    assert_eq!(value, Ok("accepted result"));
    assert_eq!(disconnected, Err(TryRecvError::Disconnected));
    assert_eq!(fresh_notification.unwrap(), 1);
    assert_eq!(recovered, Ok("fresh result"));
    assert_eq!(released.enqueued, 2);
    assert_eq!(released.dequeued, 2);
    assert_eq!(released.discarded, 0);
    assert_eq!(released.depth, 0);
    assert_eq!(released.active_queues, 0);
}

#[test]
fn outbound_notifications_follow_batches_and_sender_exit_before_a_new_queue_recovers() {
    let metrics = QueueMetrics::default();
    let deadline = Instant::now() + Duration::from_secs(10);
    let (sender, receiver, mut reader) =
        bounded_notified(8, metrics.clone(), deadline, || false).unwrap();
    let empty = notification(&mut reader);
    for value in 0..8 {
        sender.try_send(value).unwrap();
    }
    let full = sender.try_send(8);
    let first_notification = notification(&mut reader);
    let first_batch = receiver.try_iter().collect::<Vec<_>>();
    let drained_notification = notification(&mut reader);
    for value in 8..16 {
        sender.try_send(value).unwrap();
    }
    let second_notification = notification(&mut reader);
    // While the consumer takes a bounded batch, another producer can keep the
    // queue nonempty. The first replacement after acknowledgment must rearm
    // readiness independently of an empty-to-nonempty transition.
    let concurrent = sender.clone();
    let (replenish, replacements) = mpsc::sync_channel(1);
    let (completed, completion) = mpsc::sync_channel(1);
    let producer = thread::spawn(move || {
        for value in replacements {
            if completed.send(concurrent.try_send(value)).is_err() {
                break;
            }
        }
    });
    let mut second_batch = Vec::new();
    let mut replacement_results = Vec::new();
    for value in 16..24 {
        second_batch.push(receiver.try_recv());
        if replenish.send(value).is_err() {
            break;
        }
        replacement_results.push(completion.recv_timeout(Duration::from_secs(1)));
        if !matches!(replacement_results.last(), Some(Ok(Ok(())))) {
            break;
        }
    }
    drop(replenish);
    let producer_joined = producer.join();
    let replenished_notification = notification(&mut reader);
    let final_batch = receiver.try_iter().collect::<Vec<_>>();
    let before_exit = metrics.snapshot();
    let last = sender.clone();
    drop(sender);
    let still_connected = notification(&mut reader);
    drop(last);
    let sender_eof = acknowledged_before(&reader, deadline);
    let disconnected = receiver.try_recv();
    drop(receiver);
    drop(reader);
    let released = metrics.snapshot();

    let fresh_deadline = Instant::now() + Duration::from_secs(10);
    let (fresh_sender, fresh_receiver, mut fresh_reader) =
        bounded_notified(8, metrics.clone(), fresh_deadline, || false).unwrap();
    fresh_sender.try_send(24).unwrap();
    let recovered_notification = notification(&mut fresh_reader);
    drop(fresh_sender);
    let recovered = fresh_receiver.try_recv();
    let recovered_eof = acknowledged_before(&fresh_reader, fresh_deadline);
    drop(fresh_receiver);
    drop(fresh_reader);
    let recovered_metrics = metrics.snapshot();

    assert_eq!(empty.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(full, Err(TrySendError::Full(8)));
    assert_eq!(first_notification.unwrap(), 1);
    assert_eq!(first_batch, (0..8).collect::<Vec<_>>());
    assert_eq!(
        drained_notification.unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(second_notification.unwrap(), 1);
    assert!(producer_joined.is_ok());
    assert_eq!(replacement_results, vec![Ok(Ok(())); 8]);
    assert_eq!(second_batch, (8..16).map(Ok).collect::<Vec<_>>());
    assert_eq!(replenished_notification.unwrap(), 1);
    assert_eq!(final_batch, (16..24).collect::<Vec<_>>());
    assert_eq!(
        still_connected.unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(sender_eof.unwrap(), 0);
    assert_eq!(disconnected, Err(TryRecvError::Disconnected));
    assert_eq!(before_exit.enqueued, 24);
    assert_eq!(before_exit.dequeued, 24);
    assert_eq!(before_exit.full, 1);
    assert_eq!(before_exit.depth, 0);
    assert_eq!(before_exit.wait.count, 24);
    assert_eq!(released.active_queues, 0);
    assert_eq!(released.discarded, 0);
    assert_eq!(recovered_notification.unwrap(), 1);
    assert_eq!(recovered, Ok(24));
    assert_eq!(recovered_eof.unwrap(), 0);
    assert_eq!(recovered_metrics.enqueued, 25);
    assert_eq!(recovered_metrics.dequeued, 25);
    assert_eq!(recovered_metrics.active_queues, 0);
}

#[test]
fn lost_notification_reader_rejects_without_committing_and_receiver_drop_releases_pending_values() {
    let metrics = QueueMetrics::default();
    let (sender, receiver, mut reader) = bounded_notified(
        8,
        metrics.clone(),
        Instant::now() + Duration::from_secs(10),
        || false,
    )
    .unwrap();
    sender.try_send("first result").unwrap();
    let notified = notification(&mut reader);
    let committed = receiver.try_recv();
    let before_failure = metrics.snapshot();
    drop(reader);
    let rejected = sender.try_send("undeliverable result");
    let repeated = sender.try_send("later result");
    let closed = receiver.try_recv();
    let after_failure = metrics.snapshot();
    drop(receiver);
    drop(sender);

    let (fresh_sender, fresh_receiver, mut fresh_reader) = bounded_notified(
        8,
        metrics.clone(),
        Instant::now() + Duration::from_secs(10),
        || false,
    )
    .unwrap();
    fresh_sender.try_send("pending result").unwrap();
    let fresh_notification = notification(&mut fresh_reader);
    drop(fresh_receiver);
    let after_receiver_drop = fresh_sender.try_send("rejected after close");
    let receiver_eof = notification(&mut fresh_reader);
    drop(fresh_sender);
    drop(fresh_reader);
    let released = metrics.snapshot();

    assert_eq!(notified.unwrap(), 1);
    assert_eq!(committed, Ok("first result"));
    assert_eq!(
        rejected,
        Err(TrySendError::Disconnected("undeliverable result"))
    );
    assert_eq!(repeated, Err(TrySendError::Disconnected("later result")));
    assert_eq!(closed, Err(TryRecvError::Disconnected));
    assert_eq!(after_failure, before_failure);
    assert_eq!(fresh_notification.unwrap(), 1);
    assert_eq!(
        after_receiver_drop,
        Err(TrySendError::Disconnected("rejected after close"))
    );
    assert_eq!(receiver_eof.unwrap(), 0);
    assert_eq!(released.enqueued, 2);
    assert_eq!(released.dequeued, 1);
    assert_eq!(released.discarded, 1);
    assert_eq!(released.depth, 0);
    assert_eq!(released.active_queues, 0);
}

#[test]
fn saturated_notification_buffer_coalesces_commits_then_drains_and_recovers() {
    const MAX_SIGNAL_BYTES: usize = 1024 * 1024;
    let metrics = QueueMetrics::default();
    let (sender, receiver, mut reader) = bounded_notified(
        2,
        metrics.clone(),
        Instant::now() + Duration::from_secs(10),
        || false,
    )
    .unwrap();
    let normal_send = sender.try_send(0);
    let normal_notification = notification(&mut reader);
    let normal_value = receiver.try_recv();

    // Fill the actual nonblocking socket, without assuming a platform's buffer
    // capacity. After a large write blocks, use the production one-byte size
    // until that write also reports WouldBlock. No reader runs during filling.
    let (signal_bytes, saturated) = {
        let state = sender.0.state.lock().unwrap();
        let mut writer = &**state.notification.as_ref().unwrap();
        let chunk = [1_u8; 4096];
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut signal_bytes = 0;
        let mut width = chunk.len();
        let outcome = loop {
            if signal_bytes >= MAX_SIGNAL_BYTES || Instant::now() >= deadline {
                break Err(io::ErrorKind::TimedOut);
            }
            let length = width.min(MAX_SIGNAL_BYTES - signal_bytes);
            match writer.write(&chunk[..length]) {
                Ok(0) => break Err(io::ErrorKind::WriteZero),
                Ok(count) => signal_bytes += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if width == 1 {
                        break Ok(());
                    }
                    width = 1;
                }
                Err(error) => break Err(error.kind()),
            }
        };
        (signal_bytes, outcome)
    };
    let first_send = sender.try_send(1);
    let second_send = sender.try_send(2);
    let full = sender.try_send(3);
    let first_value = receiver.try_recv();
    let second_value = receiver.try_recv();
    let saturated_metrics = metrics.snapshot();

    // A fixed total byte budget and deadline bound the drain too. Reading is
    // nonblocking and the two real commits above cannot exceed two more bytes.
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut drained_bytes = 0;
    let drained = loop {
        if drained_bytes > MAX_SIGNAL_BYTES + 2 || Instant::now() >= deadline {
            break Err(io::ErrorKind::TimedOut);
        }
        match notification(&mut reader) {
            Ok(0) => break Err(io::ErrorKind::UnexpectedEof),
            Ok(count) => drained_bytes += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break Ok(()),
            Err(error) => break Err(error.kind()),
        }
    };
    let recovered_send = sender.try_send(4);
    // A successful nonblocking Unix write does not promise immediate peer-side
    // visibility after saturation on Darwin. Observe readiness within the SAME
    // original drain deadline; no missing signal or extra byte is accepted.
    let recovered_notification = {
        use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
        let mut events = [PollFd::new(reader.as_fd(), PollFlags::POLLIN)];
        let timeout =
            PollTimeout::try_from(deadline.saturating_duration_since(Instant::now())).unwrap();
        match poll(&mut events, timeout) {
            Ok(1)
                if events[0]
                    .revents()
                    .is_some_and(|f| f.contains(PollFlags::POLLIN)) =>
            {
                notification(&mut reader)
            }
            Ok(_) => Err(io::Error::from(io::ErrorKind::TimedOut)),
            Err(e) => Err(io::Error::from_raw_os_error(e as i32)),
        }
    };
    let recovered_value = receiver.try_recv();
    drop(sender);
    let sender_eof = notification(&mut reader);
    let disconnected = receiver.try_recv();
    drop(receiver);
    drop(reader);
    let released = metrics.snapshot();

    assert_eq!(normal_send, Ok(()));
    assert_eq!(normal_notification.unwrap(), 1);
    assert_eq!(normal_value, Ok(0));
    assert_eq!(
        saturated,
        Ok(()),
        "notification did not saturate within its bounded probe"
    );
    assert!(signal_bytes > 0);
    assert_eq!(first_send, Ok(()));
    assert_eq!(second_send, Ok(()));
    assert_eq!(full, Err(TrySendError::Full(3)));
    assert_eq!(first_value, Ok(1));
    assert_eq!(second_value, Ok(2));
    assert_eq!(saturated_metrics.enqueued, 3);
    assert_eq!(saturated_metrics.dequeued, 3);
    assert_eq!(saturated_metrics.full, 1);
    assert_eq!(saturated_metrics.depth, 0);
    assert_eq!(drained, Ok(()));
    assert_eq!(
        drained_bytes, signal_bytes,
        "full notification buffer must coalesce both real commits"
    );
    assert_eq!(recovered_send, Ok(()));
    assert_eq!(recovered_notification.unwrap(), 1);
    assert_eq!(recovered_value, Ok(4));
    assert_eq!(sender_eof.unwrap(), 0);
    assert_eq!(disconnected, Err(TryRecvError::Disconnected));
    assert_eq!(released.enqueued, 4);
    assert_eq!(released.dequeued, 4);
    assert_eq!(released.discarded, 0);
    assert_eq!(released.active_queues, 0);
    assert_eq!(released.wait.count, 4);
}

#[test]
fn concurrent_senders_rearm_without_eof_or_timeout_hiding_a_lost_notification() {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    use std::sync::{
        Barrier,
        atomic::{AtomicBool, Ordering},
    };

    let metrics = QueueMetrics::default();
    let (sender, receiver, reader) = bounded_notified(
        8,
        metrics.clone(),
        Instant::now() + Duration::from_secs(10),
        || false,
    )
    .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let release = Arc::new(Barrier::new(5));
    let mut owners = Vec::new();
    for producer in 0..4 {
        let sender = sender.clone();
        let release = release.clone();
        let stop = stop.clone();
        owners.push(thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut sent = 0;
            while sent < 64 && Instant::now() < deadline && !stop.load(Ordering::Acquire) {
                if sender
                    .wait_for_capacity(1, Duration::from_millis(20))
                    .is_err()
                {
                    continue;
                }
                match sender.try_send(producer * 64 + sent) {
                    Ok(()) => sent += 1,
                    Err(TrySendError::Full(_)) => {}
                    Err(TrySendError::Disconnected(_)) => break,
                }
            }
            // Retain every sender until all notifications have been observed.
            // EOF therefore cannot rescue a missing signal in this test.
            release.wait();
            sent
        }));
    }
    drop(sender);
    let mut values = Vec::new();
    let mut failure = None;
    while values.len() < 256 {
        let mut events = [PollFd::new(reader.as_fd(), PollFlags::POLLIN)];
        match poll(&mut events, PollTimeout::from(1000_u16)) {
            Ok(1) => {}
            outcome => {
                failure = Some(format!("notification stalled: {outcome:?}"));
                break;
            }
        }
        match reader.acknowledge() {
            Ok(1) => {}
            outcome => {
                failure = Some(format!("unexpected notification: {outcome:?}"));
                break;
            }
        }
        // Match the production bounded turn, including concurrent replacement
        // while the queue has never become empty.
        for _ in 0..8 {
            match receiver.try_recv() {
                Ok(value) => values.push(value),
                Err(TryRecvError::Empty) => break,
                outcome => {
                    failure = Some(format!("unexpected queue end: {outcome:?}"));
                    break;
                }
            }
        }
    }
    stop.store(true, Ordering::Release);
    release.wait();
    let sent = owners
        .into_iter()
        .map(|owner| owner.join().unwrap())
        .sum::<usize>();
    values.sort_unstable();
    let snapshot = metrics.snapshot();
    drop((reader, receiver));
    assert_eq!(failure, None);
    assert_eq!(sent, 256);
    assert_eq!(values, (0..256).collect::<Vec<_>>());
    assert_eq!(snapshot.enqueued, 256);
    assert_eq!(snapshot.dequeued, 256);
    assert_eq!(snapshot.depth, 0);
    assert_eq!(metrics.snapshot().active_queues, 0);
}

// A nonblocking stream may report WouldBlock before close becomes readable.
// Observe actual EOF through readiness, with the same original queue deadline;
// a leaked writer or lost close still fails instead of accepting any error.
fn acknowledged_before<T>(reader: &Notification<T>, deadline: Instant) -> io::Result<usize> {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    loop {
        match reader.acknowledge() {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            result => return result,
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let timeout = PollTimeout::try_from(remaining).map_err(io::Error::other)?;
        let mut events = [PollFd::new(reader.as_fd(), PollFlags::POLLIN)];
        match poll(&mut events, timeout) {
            Ok(_) | Err(nix::errno::Errno::EINTR) => {}
            Err(error) => return Err(io::Error::other(error)),
        }
    }
}
