#[cfg(unix)]
mod limits;
#[cfg(target_os = "linux")]
mod linux_sandbox;
#[cfg(target_os = "macos")]
mod macos;

use ekdys_core::MAX_JSON_BYTES;
use ekdys_executor::{ExecutorError, MAX_SOURCE_BYTES, Response, WorkerReport};
use ekdys_runtime::Limits;
use std::{
    io,
    time::{Duration, Instant},
};

pub(super) fn vm_limits() -> Limits {
    Limits {
        memory_bytes: 8 * 1024 * 1024,
        stack_bytes: 256 * 1024,
        timeout: Duration::from_millis(100),
        max_source_bytes: MAX_SOURCE_BYTES,
        max_input_bytes: MAX_JSON_BYTES,
        max_output_bytes: MAX_JSON_BYTES,
    }
}

pub(super) fn run() -> Result<(), &'static str> {
    let started = Instant::now();
    let elapsed = || u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    // Include frame reading and JSON validation in the workload's hard limits.
    // Failure must not consume input or create a VM.
    #[cfg(unix)]
    limits::apply()?;
    #[cfg(target_os = "macos")]
    macos::apply()?;
    #[cfg(target_os = "linux")]
    linux_sandbox::apply()?;
    let limits_applied_us = elapsed();
    let mut request =
        ekdys_executor::read_request(io::stdin().lock()).map_err(|error| error.code())?;
    let request_read_us = elapsed();
    let with_resources = !request.resources.is_empty();
    let result = evaluate_request(&mut request);
    drop(request);
    let evaluation_finished_us = elapsed();
    let response = match result {
        Ok(output) => Ok(Response::from_json(output)),
        Err(error) => Response::failure(error.code()),
    }
    .and_then(|response| {
        response.with_worker_report(WorkerReport {
            request_read_us,
            limits_applied_us,
            evaluation_finished_us,
        })
    })
    .map_err(|error| error.code())?;
    let stdout = io::stdout();
    ekdys_executor::write_response(stdout.lock(), &response).map_err(ExecutorError::code)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;

        // Signal the end of output before waiting for the resource channel
        // to close. The host must still confirm our exit before delivery.
        nix::sys::socket::shutdown(stdout.as_raw_fd(), nix::sys::socket::Shutdown::Write)
            .map_err(|_| ExecutorError::Transport.code())?;
    }
    if with_resources {
        ekdys_executor::require_eof(io::stdin().lock()).map_err(ExecutorError::code)?;
    }
    Ok(())
}

fn backend(entry: ekdys_core::PluginEntry) -> Option<ekdys_runtime::Backend> {
    match entry {
        #[cfg(feature = "quickjs")]
        ekdys_core::PluginEntry::JavaScript => Some(ekdys_runtime_quickjs::evaluate),
        #[cfg(not(feature = "quickjs"))]
        ekdys_core::PluginEntry::JavaScript => None,
        ekdys_core::PluginEntry::Lua => None,
    }
}

fn evaluate_request(
    request: &mut ekdys_executor::Request,
) -> Result<ekdys_core::JsonText, ekdys_runtime::RuntimeError> {
    use ekdys_runtime::{Invocation, ResourceBundle, RuntimeError};
    let evaluate = backend(request.main).ok_or(RuntimeError::BackendUnavailable)?;
    let limits = vm_limits();
    let mut call = Invocation::new(&request.source, request.input.as_validated(), limits)?;
    let with_resources = !request.resources.is_empty();
    if with_resources {
        call.resources = Some(ResourceBundle::new(
            std::mem::take(&mut request.resources),
            limits.memory_bytes,
            |index, offset, data| {
                ekdys_executor::read_resource(
                    io::stdin().lock(),
                    io::stdout().lock(),
                    index,
                    offset,
                    data,
                )
                .map_err(ExecutorError::code)
            },
        ));
    }
    if request.mode == ekdys_executor::InvocationMode::Interactive {
        call.exchange = Some(Box::new(move |text| {
            ekdys_executor::write_interaction(io::stdout().lock(), text)
                .map_err(ExecutorError::code)?;
            let result = ekdys_executor::read_interaction(io::stdin().lock())
                .map_err(ExecutorError::code)?;
            if !with_resources {
                ekdys_executor::require_eof(io::stdin().lock()).map_err(ExecutorError::code)?;
            }
            Ok(result.into_string())
        }));
    }
    call.execute(evaluate)
}

#[cfg(all(test, target_os = "macos"))]
mod sandbox_tests;
