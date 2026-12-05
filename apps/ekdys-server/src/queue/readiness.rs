//! One-shot advisory waits across two queue predicates, without helper threads
//! or descriptors. Queue -> waiter is the only lock order; waiting never holds
//! a queue lock, and registrations are removed only after releasing the waiter.

use super::Shared;
use std::{
    sync::{Arc, Condvar, Mutex, Weak},
    time::Duration,
};

#[derive(Default)]
pub(super) struct Waiter {
    signalled: Mutex<bool>,
    ready: Condvar,
}

impl Waiter {
    fn notify(&self) {
        let mut signalled = self.signalled.lock().expect("queue readiness poisoned");
        *signalled = true;
        drop(signalled);
        self.ready.notify_one();
    }

    pub(super) fn wait(&self, timeout: Duration) {
        let signalled = self.signalled.lock().expect("queue readiness poisoned");
        let _guard = self
            .ready
            .wait_timeout_while(signalled, timeout, |signalled| !*signalled)
            .expect("queue readiness poisoned");
    }
}

#[derive(Default)]
pub(super) struct Watchers(Vec<Weak<Waiter>>);

impl Watchers {
    pub(super) fn register(&mut self, waiter: &Arc<Waiter>) {
        self.0.push(Arc::downgrade(waiter));
    }

    pub(super) fn notify(&mut self) {
        // A queue transition consumes registrations once. An awakened owner
        // rechecks capacity, with no polling or repeated wake work while active.
        for waiter in self.0.drain(..).filter_map(|waiter| waiter.upgrade()) {
            waiter.notify();
        }
    }

    fn remove(&mut self, waiter: &Arc<Waiter>) {
        self.0
            .retain(|registered| registered.as_ptr() != Arc::as_ptr(waiter));
    }
}

#[derive(Clone, Copy)]
pub(super) enum Interest {
    Readable,
    Capacity,
}

pub(super) struct Registration<'a, T> {
    queue: &'a Shared<T>,
    waiter: &'a Arc<Waiter>,
    interest: Interest,
}

impl<'a, T> Registration<'a, T> {
    pub(super) fn new(queue: &'a Shared<T>, waiter: &'a Arc<Waiter>, interest: Interest) -> Self {
        Self {
            queue,
            waiter,
            interest,
        }
    }
}

impl<T> Drop for Registration<'_, T> {
    fn drop(&mut self) {
        // Cleanup must also cover an unwind without causing a second panic.
        let mut state = self
            .queue
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match self.interest {
            Interest::Readable => &mut state.readable_watchers,
            Interest::Capacity => &mut state.capacity_watchers,
        }
        .remove(self.waiter);
    }
}

#[cfg(test)]
mod tests;
