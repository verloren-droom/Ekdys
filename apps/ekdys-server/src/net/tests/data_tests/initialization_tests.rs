//! Opt-in observations of independent real application initializations.
//! Every attempt uses a fresh Engine, Host and worker/VM. No business operation
//! is retried, and a later successful attempt cannot erase an earlier failure.

use super::*;
use ekdys_executor::ExecutionReport;

const ATTEMPTS: usize = 16;
const BATCH_BUDGET: Duration = Duration::from_secs(20);

#[test]
#[ignore = "explicit fresh initialization observations; exact built worker required"]
fn independent_initializations_keep_first_samples_and_all_failures() {
    let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
        .map(PathBuf::from)
        .expect("initialization observations require the exact built worker");
    assert!(worker.is_absolute() && worker.is_file());
    let expected_view = json!({
        "inputBinding":"view","text":"Encrypted records",
        "input":{"id":"record","label":"Record operation","maxBytes":512},
        "items":[],
    });
    let started = Instant::now();
    let mut failures = Vec::with_capacity(ATTEMPTS);
    for attempt in 1..=ATTEMPTS {
        let app = Package::read(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/storage-js"),
        )
        .unwrap();
        assert_eq!(app.manifest().name, APPLICATION);
        let policy = crate::test_support::authorization_policy(&app, None);
        // Engine::new must invoke exactly one initializer. Bound the observer
        // independently too, so unexpected extra execution cannot grow a log.
        let observed = Arc::new(Mutex::new((0usize, None::<ExecutionReport>)));
        let reports = observed.clone();
        let executable = worker.clone();
        let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancellation, report| {
            let result = ekdys_executor::execute(
                ekdys_executor::WorkerCommand::new(&executable),
                source,
                input,
                Duration::from_secs(1),
                cancellation,
                report,
            );
            let mut observed = reports.lock().unwrap();
            observed.0 = observed.0.saturating_add(1);
            if observed.1.is_none() {
                observed.1 = Some(*report);
            }
            result.map_err(crate::ServerError::from)
        });
        let attempt_started = Instant::now();
        let result = Engine::new(
            app,
            None,
            Duration::from_secs(900),
            evaluate,
            crate::test_support::subject_ids(),
            policy,
            StartupAuthorization::Approved,
        );
        let elapsed_us = u64::try_from(attempt_started.elapsed().as_micros()).unwrap_or(u64::MAX);
        let observed = *observed.lock().unwrap();
        let (code, deadline, view_matches) = match &result {
            Ok(engine) => (
                "ok",
                None,
                engine.revision() == 1
                    && engine.input_revision() == 1
                    && engine.view().is_ok_and(|view| view == &expected_view),
            ),
            Err(error) => (error.code(), error.deadline_report(), false),
        };
        let passed = code == "ok"
            && view_matches
            && observed.0 == 1
            && observed.1.is_some_and(|report| {
                report.spawn_finished_us.is_some()
                    && report.response_complete_us.is_some()
                    && report.response_eof_us.is_some()
                    && report.worker_exited_us.is_some()
                    && report.cleanup_finished_us.is_some()
                    && report.worker.is_some()
            });
        println!(
            "initialization_observation {}",
            json!({"attempt":attempt,"planned_attempts":ATTEMPTS,"result":code,
                "elapsed_us":elapsed_us,"execution_count":observed.0,
                "view_matches":view_matches,"passed":passed,"report":observed.1,
                "deadline_report":deadline,
                "scope":"independent fresh Engine/Host/worker/VM; all samples retained; diagnostic, not warmup or performance qualification"})
        );
        if !passed {
            failures.push(attempt);
        }
        // No Store or network owner is attached. Dropping the entire Engine
        // ends this independent setup before the next fresh authorization owner.
        drop(result);
    }
    let within_budget = started.elapsed() < BATCH_BUDGET;
    println!(
        "initialization_observation {}",
        json!({"stage":"complete","planned_attempts":ATTEMPTS,"observed_attempts":ATTEMPTS,
            "failed_attempts":failures,"within_20s_batch_budget":within_budget,
            "passed":failures.is_empty() && within_budget})
    );
    assert!(
        failures.is_empty() && within_budget,
        "independent initialization observations failed; retain every reported attempt"
    );
}
