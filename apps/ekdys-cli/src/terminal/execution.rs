use ekdys_cli::host::CallError;
use ekdys_executor::{Cancellation, ExecutionReport, WorkerCommand};
use std::{
    io::{self, Write},
    time::Duration,
};

pub(super) fn write_interaction_failure(
    mut output: impl Write,
    report: &ExecutionReport,
) -> io::Result<()> {
    if let Some(failure) = report.interaction_failure {
        output.write_all(b"worker_interaction ")?;
        serde_json::to_writer(&mut output, &failure).map_err(io::Error::other)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

pub(super) fn evaluate(
    source: ekdys_core::PluginProgram<'_>,
    input: &str,
) -> Result<String, CallError> {
    let worker = worker_command()?;
    ekdys_executor::execute(
        worker,
        source,
        input,
        Duration::from_secs(1),
        &Cancellation::default(),
        &mut ExecutionReport::default(),
    )
    .map_err(CallError::from)
}

pub(super) fn worker_command() -> Result<WorkerCommand, &'static str> {
    Ok(WorkerCommand::new(worker_path()?))
}
pub(super) fn worker_path() -> Result<std::path::PathBuf, &'static str> {
    let executable = std::env::current_exe().map_err(|_| "worker_executable_unavailable")?;
    // Deployment installs both trusted executables in the same directory.
    // Resolve from this executable, never PATH, the caller cwd or environment;
    // a missing or invalid worker fails without falling back to the host CLI.
    let directory = executable.parent().ok_or("worker_executable_unavailable")?;
    #[cfg(target_os = "android")]
    let worker = directory.join("libekdys_worker.so");
    #[cfg(not(target_os = "android"))]
    let worker = directory.join(format!("ekdys-worker{}", std::env::consts::EXE_SUFFIX));
    Ok(worker)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn interaction_diagnostics_are_bounded_private_and_propagate_write_failures() {
        let mut report = ExecutionReport::default();
        let result = ekdys_executor::execute_interactive(
            WorkerCommand::new("/must-not-launch"),
            "synthetic private source",
            "synthetic private input",
            std::time::Instant::now() + Duration::from_secs(1),
            &Cancellation::default(),
            &mut report,
            |_| panic!("invalid input dispatched"),
        );
        assert_eq!(result.err(), Some("invalid_input"));
        let mut output = Vec::new();
        write_interaction_failure(&mut output, &report).unwrap();
        assert!(output.len() < 1024);
        let text = std::str::from_utf8(&output).unwrap();
        assert!(!text.contains("private") && !text.contains("must-not-launch"));
        let value: serde_json::Value =
            serde_json::from_str(text.strip_prefix("worker_interaction ").unwrap()).unwrap();
        assert_eq!(value["cause"]["stage"], "prepare");
        assert_eq!(value["cause"]["code"], "invalid_input");
        assert!(value["prior"].is_null() && value["worker"].is_null());
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        assert_eq!(
            write_interaction_failure(Broken, &report)
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        output.clear();
        write_interaction_failure(&mut output, &ExecutionReport::default()).unwrap();
        assert!(output.is_empty());
    }
}
