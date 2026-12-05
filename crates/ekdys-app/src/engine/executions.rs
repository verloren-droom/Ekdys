//! Fixed caller-owned observations, separate from business state and acceptance.

use ekdys_executor::ExecutionReport;
use serde::Serialize;

use super::ServerError;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Initialization,
    Client,
    Extension,
    ApplicationInvocation,
}

#[derive(Clone, Serialize)]
struct Sample {
    kind: Kind,
    subject: Option<String>,
    request_id: Option<u64>,
    error: Option<&'static str>,
    report: ExecutionReport,
}

/// Three slowest completed evaluator observations, never request contents.
#[derive(Clone, Default, Serialize)]
pub struct ExecutionMetrics {
    observed: u64,
    samples: [Option<Sample>; 3],
    #[cfg(test)]
    #[serde(skip)]
    latest: Option<ExecutionReport>,
}

impl ExecutionMetrics {
    #[cfg(test)]
    pub fn observed_count(&self) -> u64 {
        self.observed
    }

    #[cfg(test)]
    pub fn report_since(&self, observed: u64) -> Option<ExecutionReport> {
        (self.observed != observed).then_some(self.latest).flatten()
    }

    fn record(
        &mut self,
        kind: Kind,
        request: Option<(&str, u64)>,
        error: Option<ServerError>,
        report: ExecutionReport,
    ) {
        if report.elapsed_us.is_none() {
            // An alternative trusted evaluator may not use the worker executor.
            return;
        }
        self.observed = self.observed.saturating_add(1);
        #[cfg(test)]
        {
            self.latest = Some(report);
        }
        let Some(index) = self.samples.iter().position(|sample| {
            sample
                .as_ref()
                .is_none_or(|previous| report.elapsed_us > previous.report.elapsed_us)
        }) else {
            return;
        };
        let mut sample = Sample {
            kind,
            subject: request.map(|(subject, _)| subject.to_owned()),
            request_id: request.map(|(_, id)| id),
            error: error.map(ServerError::code),
            report,
        };
        for slot in &mut self.samples[index..] {
            let Some(previous) = slot.replace(sample) else {
                return;
            };
            sample = previous;
        }
    }

    pub(super) fn application(
        &mut self,
        initialization: bool,
        request: Option<(&str, u64)>,
        error: Option<ServerError>,
        report: ExecutionReport,
    ) {
        let kind = if initialization {
            Kind::Initialization
        } else if request.is_some() {
            Kind::Client
        } else {
            Kind::ApplicationInvocation
        };
        self.record(kind, request, error, report);
    }

    pub(super) fn extension(&mut self, error: Option<ServerError>, report: ExecutionReport) {
        self.record(Kind::Extension, None, error, report);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturated_observations_keep_stable_slowest_samples_within_control_budget() {
        let report = ExecutionReport {
            elapsed_us: Some(u64::MAX),
            prepared_us: Some(u64::MAX),
            launch_wait_started_us: Some(u64::MAX),
            launch_admitted_us: Some(u64::MAX),
            spawn_started_us: Some(u64::MAX),
            spawn_finished_us: Some(u64::MAX),
            request_finished_us: Some(u64::MAX),
            response_first_byte_us: Some(u64::MAX),
            response_complete_us: Some(u64::MAX),
            response_eof_us: Some(u64::MAX),
            worker_exited_us: Some(u64::MAX),
            validation_finished_us: Some(u64::MAX),
            cleanup_finished_us: Some(u64::MAX),
            idle_wait_count: u64::MAX,
            idle_wait_us: u64::MAX,
            worker: Some(ekdys_executor::WorkerReport {
                request_read_us: u64::MAX,
                limits_applied_us: u64::MAX,
                evaluation_finished_us: u64::MAX,
            }),
            interaction_failure: None,
        };
        let mut metrics = ExecutionMetrics {
            observed: u64::MAX - 1,
            ..Default::default()
        };
        const ERROR: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let subjects = [
            format!("subject:{}", "a".repeat(56)),
            format!("subject:{}", "b".repeat(56)),
        ];
        assert!(subjects.iter().all(|id| id.len() == 64));
        for subject in [&subjects[0], &subjects[1], &subjects[0], &subjects[1]] {
            metrics.application(
                false,
                Some((subject, 9_007_199_254_740_991)),
                Some(ERROR.into()),
                report,
            );
        }
        assert_eq!(metrics.observed, u64::MAX);
        assert_eq!(
            metrics
                .samples
                .each_ref()
                .map(|s| s.as_ref().unwrap().subject.as_deref()),
            [
                Some(subjects[0].as_str()),
                Some(subjects[1].as_str()),
                Some(subjects[0].as_str())
            ]
        );
        let encoded = serde_json::to_string(&metrics).unwrap();
        assert!(
            encoded.len() < 4096,
            "control line includes LF: {}",
            encoded.len() + 1
        );
        metrics.extension(None, ExecutionReport::default());
        assert_eq!(serde_json::to_string(&metrics).unwrap(), encoded);

        // A shorter subsequent call cannot evict a slow lifetime observation.
        metrics.extension(
            None,
            ExecutionReport {
                elapsed_us: Some(1),
                ..Default::default()
            },
        );
        assert_eq!(serde_json::to_string(&metrics).unwrap(), encoded);
    }
}
