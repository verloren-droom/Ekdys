//! Process entry and diagnostics; command implementations own their resources.
mod terminal;

use ekdys_cli::host::CallError;
use std::{io, process::ExitCode};

fn main() -> ExitCode {
    #[cfg(unix)]
    if let Err(error) = ekdys_executor::disable_core_dumps() {
        let _ = CallError::from(error).write_diagnostic(io::stderr().lock());
        return ExitCode::FAILURE;
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = if args.first().is_some_and(|a| a == "update") {
        ekdys_update::run(&args[1..], io::stdout().lock()).map_err(CallError::from)
    } else {
        #[cfg(unix)]
        let running = match ekdys_update::Running::acquire() {
            Ok(running) => running,
            Err(error) => {
                let _ = CallError::from(error).write_diagnostic(io::stderr().lock());
                return ExitCode::FAILURE;
            }
        };
        let result = terminal::run(&args);
        #[cfg(unix)]
        let result = match (result, running.finish(Ok(()))) {
            (result, Ok(())) => result,
            (Err(error), Err(_)) if error.code().contains("unknown") => {
                Err("update_running_unknown_cleanup_failed".into())
            }
            (_, Err(error)) => Err(error.into()),
        };
        result
    };
    if let Err(error) = result {
        // An unavailable diagnostic channel cannot report its own failure.
        // Keep the failure exit status without retrying or using worker stdout.
        let _ = error.write_diagnostic(io::stderr().lock());
        if error.code() == "worker_limits_unavailable" {
            return ExitCode::from(ekdys_executor::WORKER_LIMITS_EXIT_CODE);
        }
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
