//! One management request and its sole reply waiter's shared finite lifetime.

use super::ControlAction;
use crate::{
    Command,
    queue::{self, Wake},
};
use ekdys_executor::Cancellation;
use std::{
    sync::mpsc::{self, Receiver, SyncSender, TrySendError},
    time::{Duration, Instant},
};

/// Losing a reply does not prove that an already started action had no effect.
pub const CONTROL_REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// The original bounded management lane also interrupts the actor's input wait.
/// It carries no authority beyond the same Control and never consumes an input slot.
pub struct ControlSender {
    sender: SyncSender<Control>,
    wake: Wake<Command>,
}

impl ControlSender {
    // Rejection returns the original owned action (possibly a protected key),
    // matching SyncSender without a new allocation or an ownership-erasing error.
    #[allow(clippy::result_large_err)]
    pub fn try_send(&self, control: Control) -> Result<(), TrySendError<Control>> {
        self.sender.try_send(control)?;
        // Publish before waking; the actor checks management before business input.
        self.wake.wake();
        Ok(())
    }
}

pub fn channel(
    capacity: usize,
    input: &queue::Receiver<Command>,
) -> (ControlSender, Receiver<Control>) {
    assert!(capacity > 0, "management queue capacity must be positive");
    let (sender, receiver) = mpsc::sync_channel(capacity);
    (
        ControlSender {
            sender,
            wake: input.wake_handle(),
        },
        receiver,
    )
}

#[derive(Clone)]
pub(super) struct Operation {
    cancellation: Cancellation,
    pub(super) deadline: Instant,
}
impl Operation {
    fn new(deadline: Instant) -> Self {
        Self {
            cancellation: Cancellation::default(),
            deadline,
        }
    }
    pub(super) fn check(&self) -> Result<(), &'static str> {
        if self.cancellation.is_cancelled() {
            Err("control_cancelled")
        } else if Instant::now() >= self.deadline {
            Err("control_deadline")
        } else {
            Ok(())
        }
    }
    pub(super) fn check_current(&self) -> Result<(), &'static str> {
        self.check()?;
        crate::check_current(self.deadline)?;
        self.check()
    }
    #[cfg(any(test, all(feature = "sqlcipher", unix)))]
    pub(super) fn should_stop(&self, shutdown: &std::sync::atomic::AtomicBool) -> bool {
        shutdown.load(std::sync::atomic::Ordering::Acquire) || self.check().is_err()
    }
}

/// Trusted management owns the action; the actor owns execution and resources.
/// Construct with new so every queued action carries its original lifetime.
pub struct Control {
    pub action: ControlAction,
    pub reply: SyncSender<String>,
    pub(super) operation: Operation,
}
impl Control {
    pub fn new(action: ControlAction, deadline: Instant) -> (Self, ControlReply) {
        let operation = Operation::new(deadline);
        let (reply, response) = mpsc::sync_channel(1);
        (
            Self {
                action,
                reply,
                operation: operation.clone(),
            },
            ControlReply {
                response,
                operation,
                completed: false,
            },
        )
    }
    /// Observation only, never authority or proof of rollback.
    pub fn is_cancelled(&self) -> bool {
        self.operation.cancellation.is_cancelled()
    }
}

/// Sole waiting owner. Failed enqueue, timeout, disconnect, abandonment or
/// unwinding cancels the same request without a thread, replay or new deadline.
pub struct ControlReply {
    response: Receiver<String>,
    operation: Operation,
    completed: bool,
}
impl ControlReply {
    pub fn deadline(&self) -> Instant {
        self.operation.deadline
    }
    pub fn cancel(&self) {
        self.operation.cancellation.cancel();
    }
    pub fn wait(mut self) -> Result<String, &'static str> {
        self.operation.check()?;
        let remaining = self
            .operation
            .deadline
            .saturating_duration_since(Instant::now());
        let response = self
            .response
            .recv_timeout(remaining)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => "control_deadline",
                mpsc::RecvTimeoutError::Disconnected => "control_unavailable",
            })?;
        // Readiness can precede delivery by a scheduling delay. Receiving a
        // message alone does not make it current or roll back an applied action.
        self.operation.check()?;
        self.completed = true;
        Ok(response)
    }
}
impl Drop for ControlReply {
    fn drop(&mut self) {
        if !self.completed {
            self.operation.cancellation.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    fn management_interrupts_wait(completion_only: bool) {
        let (sender, input) = queue::bounded(1, queue::QueueMetrics::default());
        let (management, controls) = channel(8, &input);
        let (entered, started) = mpsc::sync_channel(1);
        let (finished, result) = mpsc::sync_channel(1);
        let owner = thread::spawn(move || {
            entered.send(()).unwrap();
            #[cfg(all(feature = "sqlcipher", unix))]
            let observed = if completion_only {
                input.wait_for_wake(Duration::from_secs(3))
            } else {
                matches!(
                    input.recv_timeout(Duration::from_secs(3)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                )
            };
            #[cfg(not(all(feature = "sqlcipher", unix)))]
            let observed = {
                assert!(!completion_only);
                matches!(
                    input.recv_timeout(Duration::from_secs(3)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                )
            };
            finished.send(observed).unwrap();
            input
        });
        started.recv_timeout(Duration::from_secs(3)).unwrap();
        let (request, _reply) = Control::new(
            ControlAction::Command("status".into()),
            Instant::now() + Duration::from_secs(3),
        );
        management.try_send(request).unwrap();
        // Independent long observation; this checks event delivery, not the
        // host's ability to satisfy the product25ms latency budget.
        let observed = result.recv_timeout(Duration::from_millis(500));
        if observed.is_err() {
            // Rescue the input-only implementation before asserting its failure.
            sender
                .try_send(Command::Disconnected {
                    subject: 1,
                    connection: 1,
                })
                .unwrap();
        }
        let input = owner.join().unwrap();
        assert_eq!(
            observed,
            Ok(true),
            "management must wake the actor without waiting for the fallback timer"
        );
        assert!(
            matches!(controls.try_recv().unwrap().action, ControlAction::Command(command) if command == "status")
        );
        assert!(matches!(input.try_recv(), Err(mpsc::TryRecvError::Empty)));
        sender
            .try_send(Command::Disconnected {
                subject: 1,
                connection: 2,
            })
            .unwrap();
        assert!(matches!(
            input.try_recv(),
            Ok(Command::Disconnected { connection: 2, .. })
        ));
    }

    #[test]
    fn management_publication_wakes_idle_input_without_consuming_a_command() {
        management_interrupts_wait(false);
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    #[test]
    fn management_publication_wakes_completion_only_wait_without_consuming_a_command() {
        management_interrupts_wait(true);
    }
}
