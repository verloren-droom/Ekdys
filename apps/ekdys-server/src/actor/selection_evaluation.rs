//! Actor-owned calculation slots. Authority and storage remain on the actor.
//!
//! Threads are created on demand within the deployment budget and reused.
//! Each invocation still starts its own isolated worker/VM. The actor retains
//! every thread's join owner until shutdown, including after a task panics.

use crate::{
    Command,
    engine::{EvaluatedSelection, PendingSelection, SelectionJob},
    queue::Wake,
};
use ekdys_executor::Cancellation;
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

/// Original authenticated connection and request lifetime, copied without authority.
pub(super) struct Request {
    pub subject: u8,
    pub connection: u64,
    pub closed: Arc<AtomicBool>,
    pub expires: Instant,
    pub deadline: Instant,
    pub started: Instant,
    pub shutdown: Arc<AtomicBool>,
}

/// Pure calculation inputs only; the original permit never leaves the actor.
struct Task {
    job: SelectionJob,
    closed: Arc<AtomicBool>,
    expires: Instant,
    deadline: Instant,
    shutdown: Arc<AtomicBool>,
    cancellation: Cancellation,
    result: SyncSender<EvaluatedSelection>,
}

/// An advisory exit wake also covers panics which disconnect a task's result.
struct WakeOnExit(Wake<Command>);

impl Drop for WakeOnExit {
    fn drop(&mut self) {
        self.0.wake();
    }
}

struct Calculation {
    input: Option<SyncSender<Task>>,
    handle: Option<JoinHandle<()>>,
    stopping: Arc<AtomicBool>,
    // Only the actor accesses a slot's lease. It cannot cross into a task.
    available: Rc<Cell<bool>>,
}

impl Calculation {
    fn start(wake: Wake<Command>) -> Result<Self, &'static str> {
        let (input, tasks) = mpsc::sync_channel::<Task>(1);
        let stopping = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stopping);
        let handle = thread::Builder::new()
            .name("ekdys-selection-evaluation".into())
            .spawn(move || {
                let wake = WakeOnExit(wake);
                while let Ok(task) = tasks.recv() {
                    let Task {
                        job,
                        closed,
                        expires,
                        deadline,
                        shutdown,
                        cancellation,
                        result,
                    } = task;
                    let cancelled = || {
                        let now = Instant::now();
                        stopped.load(Ordering::Acquire)
                            || cancellation.is_cancelled()
                            || closed.load(Ordering::Acquire)
                            || now >= expires
                            || shutdown.load(Ordering::Acquire)
                            || now >= deadline
                    };
                    // execute consumes and drops its bounded inputs before the
                    // result is published. A panic disconnects this one reply;
                    // WakeOnExit wakes the actor and the owner still joins it.
                    let evaluated = job.execute(&cancelled);
                    let _ = result.try_send(evaluated);
                    wake.0.wake();
                }
            })
            .map_err(|_| "worker_spawn")?;
        Ok(Self {
            input: Some(input),
            handle: Some(handle),
            stopping,
            available: Rc::new(Cell::new(true)),
        })
    }

    fn stop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        self.input.take();
    }
}

/// No threads or slot storage until the first calculation needs them.
pub(super) struct Calculations {
    slots: Vec<Calculation>,
    limit: usize,
    failed: bool,
    closed: bool,
}

impl Calculations {
    pub fn new(workers: std::num::NonZeroU32, subjects: usize) -> Self {
        // Only one selection per authenticated subject can be in flight.
        Self {
            slots: Vec::new(),
            limit: subjects.min(workers.get() as usize),
            failed: false,
            closed: false,
        }
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    fn submit(&mut self, task: Task, wake: Wake<Command>) -> Result<Rc<Cell<bool>>, &'static str> {
        if self.closed {
            return Err("worker_cancelled");
        }
        let index = match self.slots.iter().position(|slot| slot.available.get()) {
            Some(index) => index,
            None if self.slots.len() < self.limit => {
                let index = self.slots.len();
                self.slots.push(Calculation::start(wake.clone())?);
                index
            }
            None => return Err("worker_spawn"),
        };
        let slot = &mut self.slots[index];
        if slot.handle.as_ref().is_none_or(JoinHandle::is_finished) {
            // A failed thread is replaced only after its original join owner
            // observes the real terminal state. Stay within the budget.
            slot.stop();
            if let Some(handle) = slot.handle.take() {
                self.failed |= handle.join().is_err();
            }
            *slot = Calculation::start(wake)?;
        }
        let input = slot.input.as_ref().ok_or("selection_evaluation_panicked")?;
        // The slot is leased until its actor-owned Flight is finished, so it
        // can contain at most one unconsumed task and one bounded result.
        input
            .try_send(task)
            .map_err(|_| "selection_evaluation_panicked")?;
        slot.available.set(false);
        Ok(Rc::clone(&slot.available))
    }

    /// Stop every slot before joining any. Join all owners even after a panic.
    pub fn finish(&mut self) -> Result<(), &'static str> {
        self.closed = true;
        for slot in &mut self.slots {
            slot.stop();
        }
        for slot in &mut self.slots {
            if let Some(handle) = slot.handle.take() {
                self.failed |= handle.join().is_err();
            }
        }
        if self.failed {
            Err("selection_evaluation_panicked")
        } else {
            Ok(())
        }
    }
}

impl Drop for Calculations {
    fn drop(&mut self) {
        // Normal shutdown reports the error. Unwinding still stops and joins
        // every thread before the actor's Engine and Store are destroyed.
        let _ = self.finish();
    }
}

/// One actor-owned permit and its bounded calculation result, in admission FIFO.
pub(super) struct Flight {
    pub subject: u8,
    pub connection: u64,
    pub closed: Arc<AtomicBool>,
    pub expires: Instant,
    pub deadline: Instant,
    pub started: Instant,
    shutdown: Arc<AtomicBool>,
    pending: Option<PendingSelection>,
    cancellation: Cancellation,
    result: Option<Receiver<EvaluatedSelection>>,
    evaluated: Option<EvaluatedSelection>,
    slot: Option<Rc<Cell<bool>>>,
}

impl Flight {
    /// Admission failure keeps the permit in the same FIFO completion slot.
    pub fn start(
        request: Request,
        pending: PendingSelection,
        job: Option<SelectionJob>,
        wake: Wake<Command>,
        calculations: &mut Calculations,
    ) -> Self {
        let Request {
            subject,
            connection,
            closed,
            expires,
            deadline,
            started,
            shutdown,
        } = request;
        let cancellation = Cancellation::default();
        let mut flight = Self {
            subject,
            connection,
            closed,
            expires,
            deadline,
            started,
            shutdown,
            pending: None,
            cancellation,
            result: None,
            evaluated: None,
            slot: None,
        };
        flight.submit(pending, job, wake, calculations);
        flight
    }

    pub fn submit(
        &mut self,
        pending: PendingSelection,
        job: Option<SelectionJob>,
        wake: Wake<Command>,
        calculations: &mut Calculations,
    ) {
        debug_assert!(self.pending.is_none() && self.slot.is_none());
        if let Some(deadline) = pending.deadline() {
            self.deadline = self.deadline.min(deadline);
        }
        self.pending = Some(pending);
        if let Some(job) = job {
            let (result, receiver) = mpsc::sync_channel(1);
            let task = Task {
                job,
                closed: Arc::clone(&self.closed),
                expires: self.expires,
                deadline: self.deadline,
                shutdown: Arc::clone(&self.shutdown),
                cancellation: self.cancellation.clone(),
                result,
            };
            match calculations.submit(task, wake) {
                Ok(slot) => {
                    self.result = Some(receiver);
                    self.slot = Some(slot);
                }
                Err(code) => self.evaluated = Some(EvaluatedSelection::failed(code)),
            }
        }
    }

    /// Publishing a result never waits for thread exit or thread-local teardown.
    pub fn is_finished(&mut self) -> bool {
        let Some(result) = &self.result else {
            return true;
        };
        let evaluated = match result.try_recv() {
            Ok(evaluated) => evaluated,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                EvaluatedSelection::failed("selection_evaluation_panicked")
            }
        };
        self.evaluated = Some(evaluated);
        self.result = None;
        true
    }

    pub fn request_id(&self) -> u64 {
        self.pending
            .as_ref()
            .expect("flight retains its permit")
            .request_id()
    }

    pub fn cancel(&self) {
        self.cancellation.cancel();
    }

    pub fn cancellation(&self) -> Cancellation {
        self.cancellation.clone()
    }

    /// Normal completion already owns a result. Shutdown joins all calculation
    /// threads before taking their final results; neither path joins per call.
    pub fn finish(&mut self) -> (PendingSelection, Option<EvaluatedSelection>) {
        let evaluated = self.evaluated.take().or_else(|| {
            self.result.take().map(|result| {
                result
                    .recv()
                    .unwrap_or_else(|_| EvaluatedSelection::failed("selection_evaluation_panicked"))
            })
        });
        if let Some(slot) = self.slot.take() {
            slot.set(true);
        }
        let pending = self.pending.take().expect("flight retains its permit");
        (pending, evaluated)
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        // finish transfers the original permit/result without changing the
        // cancellation which final actor authorization is about to observe.
        if self.pending.is_some() {
            self.cancel();
        }
        if let Some(slot) = self.slot.take() {
            slot.set(true);
        }
    }
}
