//! Borrowed operation lifetime; original owners publish stops and reclaim resources.

use super::{Engine, ExecutionReport, ServerError};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// One ingress-to-commit budget, including time in the original input queue.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(1);

type Check<'a> = dyn Fn() -> Result<(), &'static str> + 'a;

/// This borrowed observation owns no session, authorization, task or worker.
pub struct RequestControl<'a> {
    session: Option<Session<'a>>,
    deadline: Instant,
    commit: Option<&'a Check<'a>>,
    data_write: Option<&'a Check<'a>>,
    #[cfg(feature = "sqlcipher")]
    cancellation: Option<&'a dyn ekdys_executor::CancellationSignal>,
}

#[derive(Clone, Copy)]
struct Session<'a> {
    closed: &'a AtomicBool,
    expires: Instant,
    shutdown: &'a AtomicBool,
}

impl<'a> RequestControl<'a> {
    pub fn new(
        closed: &'a AtomicBool,
        expires: Instant,
        shutdown: &'a AtomicBool,
        deadline: Instant,
    ) -> Self {
        Self {
            session: Some(Session {
                closed,
                expires,
                shutdown,
            }),
            deadline,
            commit: None,
            data_write: None,
            #[cfg(feature = "sqlcipher")]
            cancellation: None,
        }
    }

    /// A committed event owns its own deadline, independent of a client session.
    pub(super) fn extension(deadline: Instant) -> Self {
        Self {
            session: None,
            deadline,
            commit: None,
            data_write: None,
            #[cfg(feature = "sqlcipher")]
            cancellation: None,
        }
    }

    #[cfg(feature = "sqlcipher")]
    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }

    #[cfg(feature = "sqlcipher")]
    pub(super) fn until(&self, deadline: Instant) -> Self {
        Self {
            session: self.session,
            deadline: self.deadline.min(deadline),
            commit: self.commit,
            data_write: self.data_write,
            cancellation: self.cancellation,
        }
    }

    #[cfg(feature = "sqlcipher")]
    pub fn observe_cancellation(
        mut self,
        cancellation: &'a dyn ekdys_executor::CancellationSignal,
    ) -> Self {
        self.cancellation = Some(cancellation);
        self
    }

    /// Trusted ingress attaches the original identity/current owner. It is
    /// checked at sensitive boundaries, never on every VM interrupt.
    pub fn with_commit(self, current: &'a Check<'a>) -> Self {
        self.with_data_checks(current, current)
    }

    /// A remote owner can serialize the final data write with revocation
    /// without holding its lock across earlier checks and evaluations.
    pub fn with_data_checks(mut self, current: &'a Check<'a>, write: &'a Check<'a>) -> Self {
        self.commit = Some(current);
        self.data_write = Some(write);
        self
    }

    pub(super) fn check_commit(&self) -> Result<(), &'static str> {
        self.authorize(self.commit)
    }

    pub(super) fn check_data_write(&self) -> Result<(), &'static str> {
        self.authorize(self.data_write)
    }

    fn authorize(&self, check: Option<&Check<'_>>) -> Result<(), &'static str> {
        self.check()?;
        if let Some(current) = check {
            current()?;
        }
        self.check()
    }
    #[cfg(feature = "sqlcipher")]
    pub(super) fn check_bound_commit(&self) -> Result<(), &'static str> {
        if self.commit.is_none() {
            return Err("request_current_unbound");
        }
        self.check_commit()
    }
    fn check(&self) -> Result<(), &'static str> {
        let now = Instant::now();
        if let Some(session) = &self.session {
            if session.closed.load(Ordering::Acquire) || now >= session.expires {
                return Err("session_closed");
            }
            if session.shutdown.load(Ordering::Acquire) {
                return Err("server_stopping");
            }
        }
        if now >= self.deadline {
            Err(if self.session.is_some() {
                "request_expired"
            } else {
                "extension_expired"
            })
        } else {
            #[cfg(feature = "sqlcipher")]
            if self
                .cancellation
                .is_some_and(|signal| signal.is_cancelled())
            {
                return Err("worker_cancelled");
            }
            Ok(())
        }
    }
}

impl Engine {
    pub(super) fn check_request(control: Option<&RequestControl<'_>>) -> Result<(), &'static str> {
        control.map_or(Ok(()), RequestControl::check)
    }

    /// Share execution, diagnostics and cancellation across all application entry points.
    /// Final authorization and irreversible commit still belong to each caller.
    pub(super) fn evaluate_application(
        &mut self,
        input: &str,
        initialize: bool,
        request: Option<(&str, u64)>,
        control: Option<&RequestControl<'_>>,
    ) -> Result<Zeroizing<String>, ServerError> {
        Self::check_request(control)?;
        let stopped = || Self::check_request(control).is_err();
        let started = Instant::now();
        let mut report = ExecutionReport::default();
        // Adopt the returned allocation before diagnostics or caller-side
        // rejection can discard it. Moving into Zeroizing adds no copy.
        let evaluated = (self.evaluate)(self.app.program(), input, &stopped, &mut report)
            .map(Zeroizing::new)
            .map_err(|error| {
                // Preserve cleanup, protocol and runtime errors. Only the executor's
                // cancellation outcome may be refined to the original request cause.
                if error.code() == "worker_cancelled" {
                    Self::check_request(control)
                        .err()
                        .map_or(error, ServerError::from)
                } else {
                    error
                }
            });
        self.metrics.application_execution.record(started.elapsed());
        self.executions.application(
            initialize,
            request,
            evaluated.as_ref().err().copied(),
            report,
        );
        self.observe_execution_failure(evaluated.as_ref().err().copied());
        evaluated
    }
}
