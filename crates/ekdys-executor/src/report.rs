use serde::Serialize;
use std::time::Duration;

/// Fixed worker-side wall-clock checkpoints from its own run entry.
/// These times cannot be subtracted from parent-side observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerReport {
    pub request_read_us: u64,
    pub limits_applied_us: u64,
    pub evaluation_finished_us: u64,
}

impl WorkerReport {
    pub(crate) fn validate(&self) -> Result<(), crate::ExecutorError> {
        if self.limits_applied_us <= self.request_read_us
            && self.request_read_us <= self.evaluation_finished_us
        {
            Ok(())
        } else {
            Err(crate::ExecutorError::Protocol)
        }
    }
}

/// Caller-owned observations from one execution, without content or resources.
///
/// Times are cumulative parent-side microseconds, rounded down and saturated.
/// `None` means that the checkpoint was not reached; the default has not run.
/// EOF and child exit are independent observations and may occur in either order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ExecutionReport {
    /// Set on every normal return, including rejection before creating resources.
    pub elapsed_us: Option<u64>,
    /// Request validation and encoding finished; channel setup may still follow.
    pub prepared_us: Option<u64>,
    /// Exclusive launch admission only; absent on default-deny Darwin launches.
    pub launch_wait_started_us: Option<u64>,
    /// Admission plus its stop check finished, not a lock or CPU measurement.
    pub launch_admitted_us: Option<u64>,
    pub spawn_started_us: Option<u64>,
    /// The spawn call returned, including when it failed; not worker readiness.
    pub spawn_finished_us: Option<u64>,
    /// Initial request written. Resource or interaction replies can still follow.
    pub request_finished_us: Option<u64>,
    /// Initial bytes of intermediate requests are discarded with those frames.
    pub response_first_byte_us: Option<u64>,
    /// The declared frame length was first received exactly, before validation.
    pub response_complete_us: Option<u64>,
    pub response_eof_us: Option<u64>,
    /// First exchange-side exit observation, excluding cleanup kill/wait.
    pub worker_exited_us: Option<u64>,
    /// Response decoding returned, including protocol and runtime errors.
    pub validation_finished_us: Option<u64>,
    /// Explicit direct-child/channel cleanup succeeded, not a Drop fallback.
    pub cleanup_finished_us: Option<u64>,
    /// No-progress I/O waits or sleeps, excluding other scheduling/execution.
    pub idle_wait_count: u64,
    pub idle_wait_us: u64,
    /// Only a fully validated response may supply these independent checkpoints.
    pub worker: Option<WorkerReport>,
    /// Parent-owned failure context for the interactive path only.
    /// No callback text, input or resources are retained.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interaction_failure: Option<InteractionFailure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionStage {
    Prepare,
    Spawn,
    RequestWrite,
    RequestRead,
    RequestValidation,
    HostExchange,
    ReplyWrite,
    ResponseRead,
    ResponseEof,
    WorkerExit,
    ResponseValidation,
    Cleanup,
    AfterCleanup,
}

/// Fixed parent-side cause; the Host callback cannot supply diagnostic text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct InteractionCause {
    pub stage: InteractionStage,
    code: &'static str,
}

impl InteractionCause {
    pub(crate) fn new(stage: InteractionStage, code: &'static str) -> Self {
        Self {
            stage,
            code: if stage == InteractionStage::HostExchange {
                "host_exchange_failed"
            } else {
                code
            },
        }
    }

    pub fn code(self) -> &'static str {
        self.code
    }
}

/// A cleanup/control failure may supersede one original execution failure.
/// Worker checkpoints come only from a fully validated terminal response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct InteractionFailure {
    pub cause: InteractionCause,
    pub prior: Option<InteractionCause>,
    pub worker: Option<WorkerReport>,
}

pub(crate) fn microseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_microseconds_round_down_and_saturate() {
        assert_eq!(microseconds(Duration::from_nanos(999)), 0);
        assert_eq!(microseconds(Duration::from_nanos(1_999)), 1);
        assert_eq!(microseconds(Duration::from_micros(u64::MAX)), u64::MAX);
        assert_eq!(microseconds(Duration::MAX), u64::MAX);
    }
}
