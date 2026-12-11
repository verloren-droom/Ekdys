#[cfg(unix)]
mod app;
#[cfg(any(unix, test))]
mod control;
#[cfg(unix)]
mod process_name;
#[cfg(any(unix, windows))]
mod signing;

use ekdys_server::ServerError;
use std::{ffi::OsString, io, process::ExitCode};

fn main() -> ExitCode {
    if let Err(error) = run() {
        // Preserve failure even when its diagnostic cannot be sent.
        let _ = error.write_diagnostic(io::stderr().lock());
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run() -> Result<(), ServerError> {
    ekdys_executor::disable_process_dumps().map_err(ServerError::from)?;
    let mut invocation = std::env::args_os();
    let executable = invocation.next();
    #[cfg(unix)]
    process_name::Role::apply_child_name(executable.as_deref());
    #[cfg(not(unix))]
    drop(executable);
    let args: Vec<_> = invocation.collect();
    if args.first().is_some_and(|a| a == "update") {
        return ekdys_update::run(&args[1..], io::stdout().lock()).map_err(ServerError::from);
    }
    serve(&args)
}

#[cfg(unix)]
fn serve(args: &[OsString]) -> Result<(), ServerError> {
    let running = ekdys_update::Running::acquire().map_err(ServerError::from)?;
    let result = app::run(args);
    match (result, running.finish(Ok(()))) {
        (result, Ok(())) => result,
        (Err(error), Err(_)) if error.code().contains("unknown") => {
            Err("update_running_unknown_cleanup_failed".into())
        }
        (_, Err(error)) => Err(error.into()),
    }
}

#[cfg(not(unix))]
fn serve(args: &[OsString]) -> Result<(), ServerError> {
    #[cfg(windows)]
    if let Some(result) = signing::run(args) {
        return result.map_err(ServerError::from);
    }
    let _ = args;
    Err("control_unsupported".into())
}

#[cfg(any(unix, windows))]
fn write_stdout(arguments: std::fmt::Arguments<'_>) -> Result<(), &'static str> {
    use std::io::Write;

    let mut stdout = io::stdout().lock();
    stdout
        .write_fmt(arguments)
        .and_then(|_| stdout.flush())
        .map_err(|_| "control_io")
}
