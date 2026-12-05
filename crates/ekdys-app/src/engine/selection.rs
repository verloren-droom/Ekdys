//! Pure bounded selection jobs; request permits and commits stay on the actor.

use super::{
    DispatchResult, Engine, Evaluation, ExecutionReport, ParsedRequest, PendingData, PreparedData,
    PreparedDataDispatch, RequestControl, ServerError,
    publication::{PendingPublication, PreparedPublication},
};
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

/// Authority remains on the actor even while its pure selector is running.
pub enum PendingSelection {
    Data(PendingData),
    Publication(PendingPublication),
    Immediate(DispatchResult),
    Rejected { id: u64, code: &'static str },
}

impl PendingSelection {
    pub fn request_id(&self) -> u64 {
        match self {
            Self::Data(pending) => pending.request_id(),
            Self::Publication(pending) => pending.request_id(),
            Self::Rejected { id, .. } => *id,
            Self::Immediate(result) => match result {
                DispatchResult::Data(result) => result.request_id(),
                DispatchResult::Publication(result) => result.request_id(),
                _ => unreachable!("only data and publication enter selection admission"),
            },
        }
    }
}

// At most two permits are retained. Keep their small fixed footprint inline
// instead of adding a heap allocation to every data/publication request.
#[expect(
    clippy::large_enum_variant,
    reason = "two bounded actor permits stay inline without per-request boxing"
)]
pub enum PreparedSelectionDispatch {
    Selection {
        pending: PendingSelection,
        job: Option<SelectionJob>,
    },
    Other(ParsedRequest),
}

pub enum SelectionStep {
    Complete(DispatchResult),
    Evaluation { pending: PendingSelection, job: SelectionJob },
}

impl Engine {
    pub(super) fn selection_job(&self, input: Zeroizing<String>) -> SelectionJob {
        SelectionJob {
            evaluate: Arc::clone(&self.evaluate),
            package: Arc::clone(&self.app),
            input,
        }
    }

    pub fn prepare_selection_parsed(
        &mut self,
        subject: &str,
        parsed: ParsedRequest,
        control: &RequestControl<'_>,
        allow_immediate: bool,
    ) -> Result<PreparedSelectionDispatch, &'static str> {
        if parsed.is_publication() {
            let prepared = (|| {
                Self::check_request(Some(control))?;
                let subject_index = self.subject_index(subject)?;
                self.prepare_publication(
                    subject,
                    subject_index,
                    parsed.into_value()?,
                    Some(control),
                    allow_immediate,
                )
            })();
            if prepared.is_err()
                || matches!(&prepared,
                Ok(PreparedPublication::Immediate(result)) if result.is_failure())
            {
                self.metrics.rejected = self.metrics.rejected.saturating_add(1);
            }
            return prepared.map(|prepared| match prepared {
                PreparedPublication::Immediate(result) => PreparedSelectionDispatch::Selection {
                    pending: PendingSelection::Immediate(DispatchResult::Publication(result)),
                    job: None,
                },
                PreparedPublication::Evaluation { pending, job } => {
                    PreparedSelectionDispatch::Selection {
                        pending: PendingSelection::Publication(pending),
                        job,
                    }
                }
            });
        }
        self.prepare_data_parsed(subject, parsed, control)
            .map(|prepared| match prepared {
                PreparedDataDispatch::Data(PreparedData::Immediate(result)) => {
                    PreparedSelectionDispatch::Selection {
                        pending: PendingSelection::Immediate(DispatchResult::Data(result)),
                        job: None,
                    }
                }
                PreparedDataDispatch::Data(PreparedData::Evaluation { pending, job }) => {
                    PreparedSelectionDispatch::Selection {
                        pending: PendingSelection::Data(pending),
                        job: Some(job),
                    }
                }
                PreparedDataDispatch::Other(parsed) => PreparedSelectionDispatch::Other(parsed),
            })
    }

    pub fn advance_prepared_selection(
        &mut self,
        pending: PendingSelection,
        evaluated: Option<EvaluatedSelection>,
        control: Option<&RequestControl<'_>>,
    ) -> Result<SelectionStep, &'static str> {
        Ok(match pending {
            PendingSelection::Data(pending) => match self.advance_prepared_data(
                pending,
                evaluated.expect("data owns its evaluator result"),
                control,
            ) {
                PreparedData::Immediate(result) => SelectionStep::Complete(DispatchResult::Data(result)),
                PreparedData::Evaluation { pending, job } => SelectionStep::Evaluation {
                    pending: PendingSelection::Data(pending),
                    job,
                },
            },
            PendingSelection::Publication(pending) => SelectionStep::Complete(DispatchResult::Publication(
                self.finish_prepared_publication(pending, evaluated, control),
            )),
            PendingSelection::Immediate(result) => SelectionStep::Complete(result),
            PendingSelection::Rejected { code, .. } => return Err(code),
        })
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
