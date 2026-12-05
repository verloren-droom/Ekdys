//! Coordinate descriptor preparation with inheriting process launches.
//!
//! This boundary grants no authority and does not own child execution or reaping.

use std::{
    sync::{Condvar, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

static LAUNCH: Mutex<State> = Mutex::new(State {
    readers: 0,
    writer: false,
    waiting_writers: 0,
    poisoned: false,
});
static RELEASED: Condvar = Condvar::new();

struct State {
    readers: usize,
    writer: bool,
    waiting_writers: usize,
    poisoned: bool,
}

fn state() -> MutexGuard<'static, State> {
    LAUNCH.lock().unwrap_or_else(|error| {
        let mut state = error.into_inner();
        state.poisoned = true;
        state
    })
}

#[derive(Clone, Copy)]
enum Mode {
    Launch,
    Descriptors,
}

impl Mode {
    fn available(self, state: &State) -> bool {
        !state.writer
            && match self {
                Self::Launch => state.readers == 0,
                Self::Descriptors => state.waiting_writers == 0,
            }
    }
}

struct WaitingWriter;

impl WaitingWriter {
    fn enter() -> Option<Self> {
        let mut state = state();
        if state.poisoned {
            return None;
        }
        state.waiting_writers = state.waiting_writers.checked_add(1)?;
        Some(Self)
    }
}

impl Drop for WaitingWriter {
    fn drop(&mut self) {
        let mut state = state();
        state.waiting_writers -= 1;
        let notify = state.poisoned || (state.waiting_writers == 0 && !state.writer);
        drop(state);
        // Cancellation of the last waiting writer can admit readers too.
        if notify {
            RELEASED.notify_all();
        }
    }
}

struct Active(Mode);

impl Drop for Active {
    fn drop(&mut self) {
        let mut state = state();
        // A callback runs outside the state lock. Both modes must still poison
        // the boundary on unwind, before releasing their admission and waking.
        state.poisoned |= thread::panicking();
        let newly_available = match self.0 {
            Mode::Launch => {
                state.writer = false;
                true
            }
            Mode::Descriptors => {
                state.readers -= 1;
                state.readers == 0 && state.waiting_writers != 0
            }
        };
        // Readers can coexist. Only the last reader can admit a waiting
        // launch; an idle descriptor operation has nobody to wake. Poison
        // must still wake every waiter, even while other readers remain.
        let notify = state.poisoned || newly_available;
        drop(state);
        if notify {
            RELEASED.notify_all();
        }
    }
}

/// Exclusively prepare and launch a process that can inherit host descriptors.
///
/// The operation includes creation of descriptors whose close-on-exec flag
/// cannot be installed atomically, and releases temporary child-side owners
/// before returning. It must not nest this boundary or include worker I/O,
/// execution or reaping. This is not an arbitrary-descriptor allowlist.
///
/// The caller checks its original stop conditions and maps failures. `None`
/// applies only to an owner without a request deadline; it still supplies its
/// shutdown check. Waiting never extends a supplied absolute deadline.
pub fn with_launch<T, E>(
    deadline: Option<Instant>,
    mut check: impl FnMut() -> Result<(), E>,
    unavailable: E,
    operation: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let Some(_writer) = WaitingWriter::enter() else {
        return Err(unavailable);
    };
    with_boundary(deadline, &mut check, unavailable, operation, Mode::Launch)
}

/// Prepare descriptors concurrently while excluding inheriting process launches.
///
/// The operation must install and verify its descriptors' close-on-exec state
/// before returning. It must not spawn a process, nest either boundary or
/// include transport, worker execution or reaping. A launch with default-deny
/// descriptor inheritance may run outside both boundaries after preparation.
/// Stop checks, absolute deadlines and poisoned-boundary failures retain the
/// same caller-owned semantics as [`with_launch`].
pub fn with_descriptor_setup<T, E>(
    deadline: Option<Instant>,
    mut check: impl FnMut() -> Result<(), E>,
    unavailable: E,
    operation: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    with_boundary(
        deadline,
        &mut check,
        unavailable,
        operation,
        Mode::Descriptors,
    )
}

fn with_boundary<T, E>(
    deadline: Option<Instant>,
    check: &mut impl FnMut() -> Result<(), E>,
    unavailable: E,
    operation: impl FnOnce() -> Result<T, E>,
    mode: Mode,
) -> Result<T, E> {
    loop {
        let mut state = state();
        if state.poisoned {
            return Err(unavailable);
        }
        if mode.available(&state) {
            match mode {
                Mode::Launch => state.writer = true,
                Mode::Descriptors => {
                    let Some(readers) = state.readers.checked_add(1) else {
                        return Err(unavailable);
                    };
                    state.readers = readers;
                }
            }
            let active = Active(mode);
            drop(state);
            // No caller code or OS work runs while holding the predicate lock.
            // Retain the original single check on an uncontended admission.
            check()?;
            let result = operation();
            drop(active);
            return result;
        }
        drop(state);
        check()?;
        let state = self::state();
        if state.poisoned {
            return Err(unavailable);
        }
        // Recheck under the condition's lock: a release between the first
        // attempt and this wait must never be lost.
        if mode.available(&state) {
            continue;
        }
        let wait = deadline.map_or(Duration::from_millis(1), |deadline| {
            deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(1))
        });
        if wait.is_zero() {
            drop(state);
            check()?;
            return Err(unavailable);
        }
        match RELEASED.wait_timeout(state, wait) {
            Ok((state, _)) => drop(state),
            Err(error) => {
                let (mut state, _) = error.into_inner();
                state.poisoned = true;
                drop(state);
                RELEASED.notify_all();
                return Err(unavailable);
            }
        }
    }
}
