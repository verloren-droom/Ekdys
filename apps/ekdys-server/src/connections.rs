//! Scoped ownership of blocking connections. No socket waits for a busy worker.
use serde::Deserialize;
use std::{
    collections::VecDeque,
    num::NonZeroU32,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Limits {
    pub workers: NonZeroU32,
    pub accepts_per_second: NonZeroU32,
}

fn parallelism() -> usize {
    thread::available_parallelism().map_or(1, |n| n.get())
}

impl Default for Limits {
    fn default() -> Self {
        // Most connections wait for I/O. Even one CPU should support the
        // default admission policy without reserving resources in advance.
        let lanes = u32::try_from(parallelism()).unwrap_or(u32::MAX);
        Self {
            workers: NonZeroU32::new(lanes.saturating_mul(8)).unwrap(),
            accepts_per_second: NonZeroU32::new(8).unwrap(),
        }
    }
}

/// A fixed window deliberately rejects bursts instead of buffering work.
pub struct RateLimit {
    start: Instant,
    used: u32,
    limit: u32,
}

impl RateLimit {
    pub fn new(limit: NonZeroU32) -> Self {
        Self {
            start: Instant::now(),
            used: 0,
            limit: limit.get(),
        }
    }

    #[cfg(test)]
    pub(crate) fn used(&self) -> u32 {
        self.used
    }

    pub fn allow(&mut self, now: Instant) -> bool {
        if now.duration_since(self.start) >= Duration::from_secs(1) {
            self.start = now;
            self.used = 0;
        }
        if self.used >= self.limit {
            return false;
        }
        self.used += 1;
        true
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Rejected {
    Full,
    Spawn,
    Stopped,
}

struct State<T> {
    workers: usize,
    waiting: usize,
    // One distinct waiting worker is reserved for each assigned item.
    assigned: VecDeque<T>,
    closed: bool,
    failed: bool,
}

struct Pool<T, F> {
    state: Mutex<State<T>>,
    ready: Condvar,
    limit: usize,
    keep_idle: usize,
    stop: F,
}

impl<T, F: Fn()> Pool<T, F> {
    fn new(limit: NonZeroU32, stop: F) -> Self {
        Self {
            state: Mutex::new(State {
                workers: 0,
                waiting: 0,
                assigned: VecDeque::new(),
                closed: false,
                failed: false,
            }),
            ready: Condvar::new(),
            limit: limit.get() as usize,
            keep_idle: parallelism(),
            stop,
        }
    }

    fn close(&self, failed: bool) {
        let mut state = self.state.lock().unwrap();
        state.failed |= failed;
        if state.closed {
            return;
        }
        state.closed = true;
        let pending = std::mem::take(&mut state.assigned);
        drop(state);
        self.ready.notify_all();
        (self.stop)();
        drop(pending);
    }

    fn submit(&self, job: T, spawn: impl FnOnce(T) -> std::io::Result<()>) -> Result<(), Rejected> {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return Err(Rejected::Stopped);
        }
        if state.waiting > state.assigned.len() {
            state.assigned.push_back(job);
            drop(state);
            self.ready.notify_one();
            return Ok(());
        }
        if state.workers >= self.limit {
            return Err(Rejected::Full);
        }
        state.workers += 1;
        drop(state);
        if spawn(job).is_err() {
            self.state.lock().unwrap().workers -= 1;
            return Err(Rejected::Spawn);
        }
        Ok(())
    }

    fn next(&self) -> Option<T> {
        let mut state = self.state.lock().unwrap();
        // A returning worker can take over a handoff before the
        // originally notified worker wakes. Recheck under the same lock.
        if state.assigned.is_empty() && state.waiting < self.keep_idle {
            state.waiting += 1;
            while !state.closed && state.assigned.is_empty() {
                state = self.ready.wait(state).unwrap();
            }
            state.waiting -= 1;
        }
        if let Some(job) = state.assigned.pop_front() {
            return Some(job);
        }
        state.workers -= 1;
        None
    }
}

/// Stop before the scope joins its threads, including on listener unwind.
/// Any worker panic also wakes the listener and is reported after all joins.
pub fn run<T: Send, R>(
    limit: NonZeroU32,
    handle: impl Fn(T) + Sync,
    stop: impl Fn() + Sync,
    listen: impl FnOnce(&dyn Fn(T) -> Result<(), Rejected>) -> R,
) -> Result<R, &'static str> {
    let pool = Pool::new(limit, stop);
    let result = thread::scope(|scope| {
        struct Close<'a, T, F: Fn()>(&'a Pool<T, F>);
        impl<T, F: Fn()> Drop for Close<'_, T, F> {
            fn drop(&mut self) {
                self.0.close(false);
            }
        }
        let _close = Close(&pool);
        let (pool, handle) = (&pool, &handle);
        let spawn = |job| {
            thread::Builder::new()
                .name("server-connection".into())
                .spawn_scoped(scope, move || {
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        handle(job);
                        while let Some(job) = pool.next() {
                            handle(job);
                        }
                    }));
                    if result.is_err() {
                        pool.close(true);
                    }
                })
                .map(|_| ())
        };
        listen(&|job| pool.submit(job, spawn))
    });
    if pool.state.into_inner().unwrap().failed {
        Err("network_owner_failed")
    } else {
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
