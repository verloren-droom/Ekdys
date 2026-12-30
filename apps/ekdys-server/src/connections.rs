//! Scoped ownership of blocking connections. No socket waits for a busy worker.
use std::{
    collections::VecDeque,
    num::NonZeroU32,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub workers: NonZeroU32,
    pub accepts_per_second: NonZeroU32,
}

pub(crate) fn parallelism() -> NonZeroU32 {
    thread::available_parallelism()
        .map(|n| NonZeroU32::try_from(n).unwrap_or(NonZeroU32::MAX))
        .unwrap_or(NonZeroU32::MIN)
}

/// A fixed window deliberately rejects bursts instead of buffering work.
pub struct RateLimit {
    start: Instant,
    window: Duration,
    used: u32,
    limit: u32,
}

impl RateLimit {
    pub fn new(limit: NonZeroU32) -> Self {
        Self::with_window(limit, Duration::from_secs(1))
    }

    pub fn with_window(limit: NonZeroU32, window: Duration) -> Self {
        Self {
            start: Instant::now(),
            window,
            used: 0,
            limit: limit.get(),
        }
    }

    #[cfg(test)]
    pub(crate) fn used(&self) -> u32 {
        self.used
    }

    pub fn allow(&mut self, now: Instant) -> bool {
        self.try_acquire(now).is_ok()
    }

    /// Reject immediately and report the remaining window from the same clock sample.
    pub fn try_acquire(&mut self, now: Instant) -> Result<(), Duration> {
        let elapsed = now.duration_since(self.start);
        if elapsed >= self.window {
            self.start = now;
            self.used = 0;
        }
        if self.used >= self.limit {
            return Err(self.window - elapsed);
        }
        self.used += 1;
        Ok(())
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
            keep_idle: (parallelism().get() as usize).min(limit.get() as usize),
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
