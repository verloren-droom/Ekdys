#[cfg(unix)]
mod app;
#[cfg(unix)]
mod control;
#[cfg(unix)]
mod pipe_input;
#[cfg(unix)]
mod process_name;

use ekdys_server::ServerError;
use std::{io, process::ExitCode};

fn main() -> ExitCode {
    #[cfg(unix)]
    let result = ekdys_executor::disable_core_dumps()
        .map_err(ServerError::from)
        .and_then(|()| {
            let mut invocation = std::env::args_os();
            process_name::Role::apply_child_name(invocation.next().as_deref());
            let args: Vec<_> = invocation.collect();
            if args.first().is_some_and(|a| a == "update") {
                return ekdys_update::run(&args[1..], io::stdout().lock())
                    .map_err(ServerError::from);
            }
            let running = ekdys_update::Running::acquire().map_err(ServerError::from)?;
            let result = app::run();
            match (result, running.finish(Ok(()))) {
                (result, Ok(())) => result,
                (Err(error), Err(_)) if error.code().contains("unknown") => {
                    Err("update_running_unknown_cleanup_failed".into())
                }
                (_, Err(error)) => Err(error.into()),
            }
        });
    #[cfg(not(unix))]
    let result: Result<(), ServerError> = Err("control_unsupported".into());

    if let Err(error) = result {
        // Preserve failure even when its diagnostic cannot be sent.
        let _ = error.write_diagnostic(io::stderr().lock());
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
