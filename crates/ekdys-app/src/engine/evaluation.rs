//! Pure bounded selection jobs. The actor owns authority, diagnostics and commits.
use super::{Engine, Evaluation, ExecutionReport, RequestControl, ServerError};
use ekdys_executor::CancellationSignal;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// The worker sees only bounded source/input and a borrowed stop observation.
/// Each invocation still uses the trusted assembly's fresh-process evaluator.
pub struct SelectionJob {
    evaluate: Arc<Evaluation>,
    package: Arc<ekdys_package::Package>,
    input: Zeroizing<String>,
}

/// Completed evaluator output. The actor must still validate and authorize it.
pub struct EvaluatedSelection {
    result: Result<Zeroizing<String>, ServerError>,
    report: ExecutionReport,
    elapsed: Option<Duration>,
}

impl SelectionJob {
    pub fn execute(self, cancellation: &dyn CancellationSignal) -> EvaluatedSelection {
        let mut report = ExecutionReport::default();
        let (result, elapsed) = if cancellation.is_cancelled() {
            (Err("worker_cancelled".into()), None)
        } else {
            let started = Instant::now();
            let result = (self.evaluate)(
                self.package.program(),
                &self.input,
                cancellation,
                &mut report,
            )
            .map(Zeroizing::new);
            (result, Some(started.elapsed()))
        };
        EvaluatedSelection {
            result,
            report,
            elapsed,
        }
    }
}

impl EvaluatedSelection {
    /// Cleanup and task-owner failures remain fatal after every owner is joined.
    pub fn cleanup_error(&self) -> Option<&'static str> {
        let code = self.result.as_ref().err()?.code();
        matches!(
            code,
            "worker_cleanup_failed" | "selection_evaluation_panicked"
        )
        .then_some(code)
    }

    /// Task admission or panic failures never fabricate a worker observation.
    pub fn failed(code: &'static str) -> Self {
        Self {
            result: Err(code.into()),
            report: ExecutionReport::default(),
            elapsed: None,
        }
    }
}

impl Engine {
    pub(super) fn selection_job(&self, input: Zeroizing<String>) -> SelectionJob {
        SelectionJob {
            evaluate: Arc::clone(&self.evaluate),
            package: Arc::clone(&self.app),
            input,
        }
    }

    /// Account once, preserve real executor failures, and refine cancellation only.
    pub(super) fn finish_selection_evaluation(
        &mut self,
        evaluated: EvaluatedSelection,
        subject: &str,
        id: u64,
        control: Option<&RequestControl<'_>>,
    ) -> Result<Zeroizing<String>, &'static str> {
        let evaluated_result = evaluated.result.map_err(|error| {
            if error.code() == "worker_cancelled" {
                Self::check_request(control)
                    .err()
                    .map_or(error, ServerError::from)
            } else {
                error
            }
        });
        if let Some(elapsed) = evaluated.elapsed {
            self.metrics.application_execution.record(elapsed);
        }
        self.executions.application(
            false,
            Some((subject, id)),
            evaluated_result.as_ref().err().copied(),
            evaluated.report,
        );
        self.observe_execution_failure(evaluated_result.as_ref().err().copied());
        evaluated_result.map_err(ServerError::code)
    }
}
