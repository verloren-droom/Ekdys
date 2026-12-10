//! Dedicated trusted computation child; Host authority stays in its caller.

#[cfg(any(unix, windows))]
mod invocation;

use std::{
    io::{self, Write},
    process::ExitCode,
};

#[cfg(unix)]
fn run() -> Result<(), &'static str> {
    ekdys_executor::disable_process_dumps()?;
    // The executor sets / before exec on macOS; enforce it here as well for
    // direct invocation. This entry cannot protect another launcher's pre-main.
    std::env::set_current_dir("/").map_err(|_| "worker_directory_unavailable")?;
    if std::env::args_os().nth(1).is_some() {
        return Err("worker_arguments_invalid");
    }
    invocation::run()
}

#[cfg(windows)]
fn run() -> Result<(), &'static str> {
    ekdys_executor::disable_process_dumps()?;
    ekdys_windows_worker::admit_current_worker().map_err(|_| "worker_limits_unavailable")?;
    if std::env::args_os().nth(1).is_some() {
        return Err("worker_arguments_invalid");
    }
    invocation::run()
}

#[cfg(not(any(unix, windows)))]
fn run() -> Result<(), &'static str> {
    Err("worker_limits_unavailable")
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        // Admission may have rejected stderr itself. Report this fixed failure
        // only through the reserved exit code, without touching an untrusted sink.
        Err("worker_limits_unavailable") => ExitCode::from(ekdys_executor::WORKER_LIMITS_EXIT_CODE),
        Err(error) => {
            // Diagnostics never share the response channel or contain input.
            // A failed write cannot change the actual failure exit status.
            let mut output = io::stderr().lock();
            let _ = writeln!(output, "{error}").and_then(|()| output.flush());
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(test, unix))]
mod entry_tests;
