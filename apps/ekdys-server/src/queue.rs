//! Bounded actor/connection mailboxes with exact, content-free queue counters.
//!
//! Queue mutations hold the queue lock before the shared metrics lock, which
//! serializes content changes across its group, including their exact peak.
//! Snapshots only hold the metrics lock; payload destructors run outside both locks.

use crate::timing::Timing;
use serde::Serialize;
mod readiness;
use readiness::{Interest, Waiter, Watchers};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        mpsc::{RecvTimeoutError, TryRecvError, TrySendError},
    },
    time::{Duration, Instant},
};
#[cfg(unix)]
use std::{
    io::{self, Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
};

#[cfg(test)]
mod tests;
#[cfg(all(test, unix))]
mod wakeup_tests;

/// Combines successive/concurrent connection queues without keeping their
/// messages, identities or dead queue owners alive.
#[derive(Clone, Default)]
pub struct QueueMetrics(Arc<Mutex<Snapshot>>);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Snapshot {
    pub depth: usize,
    pub peak_depth: usize,
    pub peak_queue_depth: usize,
    pub full: u64,
    pub enqueued: u64,
    pub dequeued: u64,
    pub discarded: u64,
    pub active_queues: usize,
    /// Residence time of dequeued values; discarded values are not samples.
    pub wait: Timing,
}

impl QueueMetrics {
    pub fn snapshot(&self) -> Snapshot {
        *self.0.lock().expect("queue metrics poisoned")
    }
}

struct Timed<T> {
    value: T,
    enqueued: Instant,
}

#[cfg(windows)]
type ReadableSignal = Arc<dyn Fn() + Send + Sync>;

struct State<T> {
    values: VecDeque<Timed<T>>,
    reserved: usize,
    read_waiters: usize,
    wake_waiters: usize,
    space_waiters: usize,
    senders: usize,
    receiver_alive: bool,
    wake_pending: bool,
    readable_watchers: Watchers,
    #[cfg(windows)]
    readable_signal: Option<ReadableSignal>,
    capacity_watchers: Watchers,
    #[cfg(unix)]
    notification: Option<Arc<UnixStream>>,
    #[cfg(unix)]
    notification_pending: bool,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    ready: Condvar,
    space: Condvar,
    capacity: usize,
    metrics: QueueMetrics,
}

pub struct Sender<T>(Arc<Shared<T>>);
pub struct Receiver<T>(Arc<Shared<T>>);

/// The sole signal reader shares the enqueue predicate, not the payload owner.
/// Reading and rearming under that lock prevents a concurrent send from losing
/// its signal. No descriptor clone or independent queue-depth state is needed.
#[cfg(unix)]
pub(crate) struct Notification<T> {
    reader: UnixStream,
    shared: Arc<Shared<T>>,
}

#[cfg(unix)]
impl<T> AsFd for Notification<T> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.reader.as_fd()
    }
}

#[cfg(unix)]
impl<T> Notification<T> {
    pub(crate) fn acknowledge(&self) -> io::Result<usize> {
        let mut state = self.shared.state.lock().expect("queue state poisoned");
        let result = (&self.reader).read(&mut [0; 64]);
        if result.is_ok() {
            state.notification_pending = false;
        }
        result
    }
}

#[cfg(unix)]
impl<T> Drop for Notification<T> {
    fn drop(&mut self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.receiver_alive = false;
        state.notification.take();
        state.readable_watchers.notify();
        state.capacity_watchers.notify();
        drop(state);
        self.shared.ready.notify_all();
        self.shared.space.notify_all();
    }
}

/// One mailbox slot, reserved before a network owner reads another message.
/// It holds sender lifetime but neither a payload nor authority to execute it.
pub(crate) struct Permit<T> {
    sender: Sender<T>,
    reserved: bool,
}

/// Advisory completion wake, without message capacity or sender authority.
pub(crate) struct Wake<T>(Arc<Shared<T>>);

impl<T> Clone for Wake<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Wake<T> {
    pub(crate) fn wake(&self) {
        // A task also notifies while unwinding. Poison here must not cause a
        // second panic; the receiver still rejects its poisoned business state.
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Coalesce completions until the actor returns to its owned join checks.
        // This shares the receive predicate's lock, so an early wake is retained.
        let notify = !state.wake_pending && (state.read_waiters != 0 || state.wake_waiters != 0);
        state.wake_pending = true;
        drop(state);
        if notify {
            self.0.ready.notify_one();
        }
    }
}

/// Capacity bounds reservations and messages. Allocate only on actual enqueue.
pub fn bounded<T>(capacity: usize, metrics: QueueMetrics) -> (Sender<T>, Receiver<T>) {
    assert!(capacity > 0, "mailbox capacity must be positive");
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            values: VecDeque::new(),
            reserved: 0,
            read_waiters: 0,
            wake_waiters: 0,
            space_waiters: 0,
            senders: 1,
            receiver_alive: true,
            wake_pending: false,
            readable_watchers: Watchers::default(),
            #[cfg(windows)]
            readable_signal: None,
            capacity_watchers: Watchers::default(),
            #[cfg(unix)]
            notification: None,
            #[cfg(unix)]
            notification_pending: false,
        }),
        ready: Condvar::new(),
        space: Condvar::new(),
        capacity,
        metrics,
    });
    shared
        .metrics
        .0
        .lock()
        .expect("queue metrics poisoned")
        .active_queues += 1;
    (Sender(shared.clone()), Receiver(shared))
}

/// The connection owns the returned reader. Notifications carry no payload and
/// remain advisory: the original receiver is the only source of queued values.
#[cfg(unix)]
pub(crate) fn bounded_notified<T>(
    capacity: usize,
    metrics: QueueMetrics,
    deadline: Instant,
    mut stopped: impl FnMut() -> bool,
) -> io::Result<(Sender<T>, Receiver<T>, Notification<T>)> {
    let (reader, writer) = ekdys_executor::with_descriptor_setup(
        Some(deadline),
        || {
            if stopped() {
                Err(io::ErrorKind::ConnectionAborted.into())
            } else if Instant::now() >= deadline {
                Err(io::ErrorKind::TimedOut.into())
            } else {
                Ok(())
            }
        },
        io::ErrorKind::Other.into(),
        UnixStream::pair,
    )?;
    reader.set_nonblocking(true)?;
    writer.set_nonblocking(true)?;
    let (sender, receiver) = bounded(capacity, metrics);
    sender
        .0
        .state
        .lock()
        .expect("queue state poisoned")
        .notification = Some(Arc::new(writer));
    let notification = Notification {
        reader,
        shared: sender.0.clone(),
    };
    Ok((sender, receiver, notification))
}

impl<T> Sender<T> {
    /// Advisory producer backpressure. The sole actor producer rechecks its
    /// request lifetime after yielding; this does not reserve or enqueue data.
    pub(crate) fn wait_for_capacity(
        &self,
        slots: usize,
        timeout: Duration,
    ) -> Result<(), TrySendError<()>> {
        assert!(slots > 0 && slots <= self.0.capacity);
        let mut state = self.0.state.lock().expect("queue state poisoned");
        if state.receiver_alive
            && state.values.len() + state.reserved > self.0.capacity - slots
            && !timeout.is_zero()
        {
            // Register under the predicate lock before releasing it to wait.
            // Consumers skip capacity wake syscalls when nobody needs space.
            state.space_waiters = state
                .space_waiters
                .checked_add(1)
                .expect("too many queue waiters");
            (state, _) = self
                .0
                .space
                .wait_timeout_while(state, timeout, |state| {
                    state.receiver_alive
                        && state.values.len() + state.reserved > self.0.capacity - slots
                })
                .expect("queue state poisoned");
            state.space_waiters -= 1;
        }
        if !state.receiver_alive {
            Err(TrySendError::Disconnected(()))
        } else if state.values.len() + state.reserved > self.0.capacity - slots {
            Err(TrySendError::Full(()))
        } else {
            Ok(())
        }
    }

    pub(crate) fn try_reserve(&self) -> Result<Permit<T>, TrySendError<()>> {
        let mut state = self.0.state.lock().expect("queue state poisoned");
        if !state.receiver_alive {
            return Err(TrySendError::Disconnected(()));
        }
        if state.values.len() + state.reserved == self.0.capacity {
            // No message has been read or offered yet. The connection records
            // this backpressure separately from a failed payload admission.
            return Err(TrySendError::Full(()));
        }
        state.senders = state
            .senders
            .checked_add(1)
            .expect("too many queue senders");
        state.reserved += 1;
        Ok(Permit {
            sender: Self(self.0.clone()),
            reserved: true,
        })
    }

    /// Enqueue never waits for space; the caller retains a rejected value.
    /// Success confirms queue acceptance, independently of later delivery.
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        let state = self.0.state.lock().expect("queue state poisoned");
        if !state.receiver_alive {
            return Err(TrySendError::Disconnected(value));
        }
        if state.values.len() + state.reserved == self.0.capacity {
            let mut metrics = self.0.metrics.0.lock().expect("queue metrics poisoned");
            metrics.full = metrics.full.saturating_add(1);
            return Err(TrySendError::Full(value));
        }
        self.send_reserved(state, value)
    }

    fn send_reserved(
        &self,
        mut state: MutexGuard<'_, State<T>>,
        value: T,
    ) -> Result<(), TrySendError<T>> {
        let was_empty = state.values.is_empty();
        let notify = was_empty && state.read_waiters != 0;
        #[cfg(windows)]
        let signal = if was_empty {
            state.readable_signal.clone()
        } else {
            None
        };
        // Growth can move a large mailbox. Other connections sharing the
        // aggregate counters need not wait for this allocation.
        state.values.reserve(1);
        let mut metrics = self.0.metrics.0.lock().expect("queue metrics poisoned");
        state.values.push_back(Timed {
            value,
            enqueued: Instant::now(),
        });
        metrics.depth += 1;
        metrics.peak_depth = metrics.peak_depth.max(metrics.depth);
        metrics.peak_queue_depth = metrics.peak_queue_depth.max(state.values.len());
        metrics.enqueued = metrics.enqueued.saturating_add(1);
        drop(metrics);
        if was_empty {
            state.readable_watchers.notify();
        }
        // Claim the next advisory signal with the committed value. Sharing the
        // existing writer does not duplicate its FD or retain any queued data.
        #[cfg(unix)]
        let notification = if state.notification_pending {
            None
        } else {
            let writer = state.notification.as_ref().map(Arc::clone);
            state.notification_pending = writer.is_some();
            writer
        };
        drop(state);
        if notify {
            self.0.ready.notify_one();
        }
        #[cfg(windows)]
        if let Some(signal) = signal {
            signal();
        }
        // A socket wake can immediately schedule its reader. Finish publishing
        // and release both locks before it can contend for the queue predicate.
        #[cfg(unix)]
        if let Some(writer) = notification {
            loop {
                match (&*writer).write(&[1]) {
                    Ok(1) => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    _ => {
                        let mut state = self.0.state.lock().expect("queue state poisoned");
                        state.receiver_alive = false;
                        state.notification.take();
                        state.readable_watchers.notify();
                        state.capacity_watchers.notify();
                        drop(state);
                        self.0.ready.notify_all();
                        self.0.space.notify_all();
                        // The value is already accepted and may be consumed.
                        // EOF closes the delivery owner; never return that value
                        // as uncommitted or permit a caller to enqueue it again.
                        break;
                    }
                }
            }
        }
        Ok(())
    }
}

impl<T> Permit<T> {
    pub(crate) fn send(mut self, value: T) -> Result<(), TrySendError<T>> {
        let mut state = self.sender.0.state.lock().expect("queue state poisoned");
        state.reserved -= 1;
        self.reserved = false;
        if !state.receiver_alive {
            return Err(TrySendError::Disconnected(value));
        }
        self.sender.send_reserved(state, value)
    }
}

impl<T> Drop for Permit<T> {
    fn drop(&mut self) {
        if self.reserved {
            let mut state = self.sender.0.state.lock().expect("queue state poisoned");
            state.reserved -= 1;
            state.capacity_watchers.notify();
            let notify = state.space_waiters != 0;
            drop(state);
            if notify {
                self.sender.0.space.notify_all();
            }
        }
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        let mut state = self.0.state.lock().expect("queue state poisoned");
        state.senders = state
            .senders
            .checked_add(1)
            .expect("too many queue senders");
        Self(self.0.clone())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().expect("queue state poisoned");
        state.senders -= 1;
        let disconnected = state.senders == 0;
        if disconnected {
            state.readable_watchers.notify();
        }
        #[cfg(unix)]
        if disconnected {
            // Shared also belongs to Receiver; explicitly release the sole
            // writer so the connection observes EOF when the last sender exits.
            state.notification.take();
        }
        #[cfg(windows)]
        let signal = if disconnected {
            state.readable_signal.take()
        } else {
            None
        };
        drop(state);
        #[cfg(windows)]
        if let Some(signal) = signal {
            signal();
        }
        if disconnected {
            self.0.ready.notify_all();
        }
    }
}

impl<T> Receiver<T> {
    #[cfg(windows)]
    pub(crate) fn set_readable_signal(&mut self, signal: impl Fn() + Send + Sync + 'static) {
        let mut state = self.0.state.lock().expect("queue state poisoned");
        // The outbound mailbox is configured before its sender is published.
        debug_assert!(state.values.is_empty() && state.senders == 1);
        state.readable_signal = Some(Arc::new(signal));
    }

    /// A backpressured connection must resume for either outbound data or input
    /// capacity. Both registrations share their queue's predicate lock, and a
    /// retained one-shot wake covers a change before the actual wait begins.
    /// A wake grants no capacity; the connection still reserves on its next turn.
    pub(crate) fn wait_readable_or_capacity<U>(&self, input: &Sender<U>, timeout: Duration) {
        if timeout.is_zero() {
            return;
        }
        let waiter = Arc::new(Waiter::default());
        let _readable = {
            let mut state = self.0.state.lock().expect("queue state poisoned");
            if !state.values.is_empty() || state.senders == 0 || !state.receiver_alive {
                return;
            }
            state.readable_watchers.register(&waiter);
            readiness::Registration::new(&self.0, &waiter, Interest::Readable)
        };
        let _capacity = {
            let mut state = input.0.state.lock().expect("queue state poisoned");
            if !state.receiver_alive || state.values.len() + state.reserved < input.0.capacity {
                return;
            }
            state.capacity_watchers.register(&waiter);
            readiness::Registration::new(&input.0, &waiter, Interest::Capacity)
        };
        waiter.wait(timeout);
    }

    pub(crate) fn wake_handle(&self) -> Wake<T> {
        Wake(self.0.clone())
    }

    fn pop(&self, state: &mut State<T>) -> Option<T> {
        if state.values.is_empty() {
            return None;
        }
        let mut metrics = self.0.metrics.0.lock().expect("queue metrics poisoned");
        let value = state.values.pop_front().expect("nonempty queue");
        metrics.depth -= 1;
        metrics.dequeued = metrics.dequeued.saturating_add(1);
        metrics.wait.record(value.enqueued.elapsed());
        drop(metrics);
        state.capacity_watchers.notify();
        // A bounded producer may be retaining its original command until the
        // network consumer frees enough space for that command's complete reply.
        if state.space_waiters != 0 {
            self.0.space.notify_all();
        }
        Some(value.value)
    }

    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        let mut state = self.0.state.lock().expect("queue state poisoned");
        self.pop(&mut state)
            .ok_or(if state.senders == 0 || !state.receiver_alive {
                TryRecvError::Disconnected
            } else {
                TryRecvError::Empty
            })
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<T, RecvTimeoutError> {
        let mut state = self.0.state.lock().expect("queue state poisoned");
        state.read_waiters = state
            .read_waiters
            .checked_add(1)
            .expect("too many queue readers");
        let (mut state, _) = self
            .0
            .ready
            .wait_timeout_while(state, timeout, |state| {
                state.values.is_empty()
                    && state.senders != 0
                    && state.receiver_alive
                    && !state.wake_pending
            })
            .expect("queue state poisoned");
        state.read_waiters -= 1;
        if state.wake_pending {
            state.wake_pending = false;
            return Err(RecvTimeoutError::Timeout);
        }
        self.pop(&mut state)
            .ok_or(if state.senders == 0 || !state.receiver_alive {
                RecvTimeoutError::Disconnected
            } else {
                RecvTimeoutError::Timeout
            })
    }

    /// Wait for completion while the actor already owns one blocked command.
    /// Queued commands and sender notifications do not satisfy this predicate;
    /// no value is consumed and spurious wakes retain the original timeout.
    #[cfg(all(feature = "sqlcipher", unix))]
    pub(crate) fn wait_for_wake(&self, timeout: Duration) -> bool {
        let mut state = self.0.state.lock().expect("queue state poisoned");
        state.wake_waiters = state
            .wake_waiters
            .checked_add(1)
            .expect("too many completion waiters");
        let (mut state, _) = self
            .0
            .ready
            .wait_timeout_while(state, timeout, |state| !state.wake_pending)
            .expect("queue state poisoned");
        state.wake_waiters -= 1;
        let pending = state.wake_pending;
        state.wake_pending = false;
        pending
    }

    #[cfg(test)]
    pub(crate) fn try_iter(&self) -> impl Iterator<Item = T> + '_ {
        std::iter::from_fn(|| self.try_recv().ok())
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let values = {
            let mut state = self.0.state.lock().expect("queue state poisoned");
            state.receiver_alive = false;
            state.readable_watchers.notify();
            state.capacity_watchers.notify();
            #[cfg(windows)]
            state.readable_signal.take();
            #[cfg(unix)]
            state.notification.take();
            let mut metrics = self.0.metrics.0.lock().expect("queue metrics poisoned");
            let values = std::mem::take(&mut state.values);
            metrics.depth -= values.len();
            metrics.discarded = metrics.discarded.saturating_add(values.len() as u64);
            metrics.active_queues -= 1;
            values
        };
        // Command payloads can contain senders for other queues. Their Drop must
        // not run under either lock, including during actor shutdown.
        self.0.ready.notify_all();
        self.0.space.notify_all();
        drop(values);
    }
}
