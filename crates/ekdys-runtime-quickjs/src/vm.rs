use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use ekdys_core::{JsonText, JsonTextRef};
use rquickjs::{Context, Function, Persistent, Runtime, Value, function::MutFn};
use std::sync::Mutex;

use ekdys_runtime::{Invocation, Limits, PeerExchange, ResourceBundle, RuntimeError};

mod resources;

#[derive(Default)]
struct EvaluationState {
    interrupted: AtomicBool,
    output_too_large: AtomicBool,
    output_bytes: AtomicUsize,
    resumed_deadline: Mutex<Option<Instant>>,
}

pub fn evaluate(call: Invocation<'_>) -> Result<JsonText, RuntimeError> {
    let deadline = call.deadline();
    check_deadline(deadline)?;
    let runtime = Runtime::new().map_err(|_| RuntimeError::Initialization)?;
    evaluate_in_runtime(
        &runtime,
        call.source(),
        call.input().as_str(),
        call.limits(),
        deadline,
        Arc::new(EvaluationState::default()),
        (call.exchange, call.resources),
    )
}

// Borrow the owned VM only for this invocation; no JS value or context escapes.
// Keeping this boundary private also lets tests observe the real runtime and
// interrupt capture being released on every execution and conversion path.
fn evaluate_in_runtime(
    runtime: &Runtime,
    source: &str,
    input_json: &str,
    limits: Limits,
    deadline: Instant,
    state: Arc<EvaluationState>,
    (exchange, resources): (Option<PeerExchange>, Option<ResourceBundle>),
) -> Result<JsonText, RuntimeError> {
    runtime.set_memory_limit(limits.memory_bytes);
    runtime.set_max_stack_size(limits.stack_bytes);
    let interrupt_state = Arc::clone(&state);
    runtime.set_interrupt_handler(Some(Box::new(move || {
        let expired = Instant::now() >= current_deadline(deadline, &interrupt_state);
        if expired {
            interrupt_state.interrupted.store(true, Ordering::Relaxed);
        }
        expired
    })));
    let context = Context::full(runtime).map_err(|_| RuntimeError::Initialization)?;

    let replacer = context.with(|ctx| {
        if let Some(resources) = resources {
            resources::install(resources, &ctx).map_err(|_| RuntimeError::Initialization)?;
        }
        let create_replacer: Function = ctx
            .eval(include_str!("output.js"))
            .map_err(|_| classify_error(deadline, &state, RuntimeError::Initialization))?;
        // Capture only Rust flags, never JS objects in a Rust callback cycle.
        // The existing interrupt capture and this rejection share one owner.
        let output_state = Arc::clone(&state);
        let validate = Function::new(ctx.clone(), move |value: Value<'_>, string_bytes: usize| {
            json_replacer(&value)?;
            // Synchronous callbacks count a conservative lower bound only;
            // exact completed bytes and grammar are checked independently.
            let bytes = if value.is_string() {
                string_bytes
            } else if value.is_null() {
                4
            } else if let Some(value) = value.as_bool() {
                if value { 4 } else { 5 }
            } else if value.is_object() {
                2
            } else {
                1
            };
            let bytes = output_state
                .output_bytes
                .load(Ordering::Relaxed)
                .saturating_add(bytes);
            output_state.output_bytes.store(bytes, Ordering::Relaxed);
            if bytes > limits.max_output_bytes.min(ekdys_core::MAX_JSON_BYTES) {
                output_state.output_too_large.store(
                    limits.max_output_bytes <= ekdys_core::MAX_JSON_BYTES,
                    Ordering::Relaxed,
                );
                return Err(rquickjs::Error::new_from_js("value", "JSON"));
            }
            Ok(())
        })
        .map_err(|_| RuntimeError::Initialization)?;
        let replacer: Function = create_replacer
            .call((validate,))
            .map_err(|_| classify_error(deadline, &state, RuntimeError::Initialization))?;
        ctx.eval::<(), _>(source)
            .map_err(|_| classify_error(deadline, &state, RuntimeError::Script))?;
        // This local handle belongs to this invocation and is consumed below.
        // JS captures stay in a VM-traced closure, not a Rust callback cycle.
        Ok(Persistent::save(&ctx, replacer))
    })?;
    // Runtime methods acquire the VM lock; call outside Context::with.
    if exchange.is_none() {
        reject_pending_jobs(runtime)?;
    }
    check_deadline(current_deadline(deadline, &state))?;

    let output = context.with(|ctx| {
        let handler: Function = ctx
            .globals()
            .get("handle")
            .map_err(|_| classify_error(deadline, &state, RuntimeError::MissingHandler))?;
        let input = ctx
            .json_parse(input_json)
            .map_err(|_| classify_error(deadline, &state, RuntimeError::InvalidInput))?;
        let interactive = exchange.is_some();
        let mut value: Value = if interactive {
            let callback_state = Arc::clone(&state);
            let mut callback = exchange;
            let bridge = Function::new(
                ctx.clone(),
                MutFn::new(move |request: String| -> rquickjs::Result<String> {
                    let request = ekdys_core::JsonText::new(request)
                        .map_err(|_| rquickjs::Error::new_from_js("request", "peer"))?;
                    let now = Instant::now();
                    let remaining = current_deadline(deadline, &callback_state)
                        .checked_duration_since(now)
                        .ok_or_else(|| rquickjs::Error::new_from_js("deadline", "peer"))?;
                    let exchange = callback
                        .take()
                        .ok_or_else(|| rquickjs::Error::new_from_js("consumed", "peer"))?;
                    let result = exchange(&request);
                    *callback_state
                        .resumed_deadline
                        .lock()
                        .map_err(|_| rquickjs::Error::new_from_js("state", "peer"))? =
                        Some(Instant::now() + remaining);
                    let result =
                        result.map_err(|_| rquickjs::Error::new_from_js("exchange", "peer"))?;
                    ekdys_core::validate_json(&result)
                        .map_err(|_| rquickjs::Error::new_from_js("result", "peer"))?;
                    Ok(result)
                }),
            )
            .map_err(|_| RuntimeError::Initialization)?;
            handler.call((input, bridge))
        } else {
            handler.call((input,))
        }
        .map_err(|_| classify_error(deadline, &state, RuntimeError::Script))?;
        if value.is_promise() {
            if !interactive {
                return Err(RuntimeError::AsyncUnsupported);
            }
            let promise = value.into_promise().ok_or(RuntimeError::InvalidOutput)?;
            value = promise
                .finish::<Value>()
                .map_err(|_| classify_error(deadline, &state, RuntimeError::Script))?;
        }
        // Validate each value as the engine serializes it, so an accessor is
        // not read once by a validator and again with different data by JSON.
        // This callback has no host authority and is never exposed globally.
        let replacer = replacer
            .restore(&ctx)
            .map_err(|_| RuntimeError::Initialization)?;
        let serialized = ctx
            .json_stringify_replacer(value, replacer)
            .map_err(|_| classify_error(deadline, &state, RuntimeError::InvalidOutput))?
            .ok_or(RuntimeError::InvalidOutput)?;
        // Conversion is allocated by the engine under its memory budget. Check
        // its exact UTF-8 length before copying any result into a Rust String.
        let serialized = serialized
            .to_cstring()
            .map_err(|_| classify_error(deadline, &state, RuntimeError::InvalidOutput))?;
        if serialized.len() > limits.max_output_bytes {
            return Err(RuntimeError::OutputTooLarge);
        }
        let validated =
            JsonTextRef::new(serialized.as_str()).map_err(|_| RuntimeError::InvalidOutput)?;
        // Own cleanup until all runtime checks accept delivery. A late timeout
        // or a job queued by a serialization hook must discard this copy too.
        let output = validated.to_owned();
        check_deadline(current_deadline(deadline, &state))?;
        Ok(output)
    })?;
    reject_pending_jobs(runtime)?;
    check_deadline(current_deadline(deadline, &state))?;
    Ok(output)
}

fn json_replacer(value: &Value<'_>) -> rquickjs::Result<()> {
    if value.is_undefined()
        || value.is_function()
        || value.is_symbol()
        || value.is_big_int()
        || value.is_promise()
        || value.as_number().is_some_and(|number| {
            !number.is_finite() || (number.fract() == 0.0 && number.abs() > 9_007_199_254_740_991.0)
        })
    {
        Err(rquickjs::Error::new_from_js("value", "JSON"))
    } else {
        Ok(())
    }
}

fn reject_pending_jobs(runtime: &Runtime) -> Result<(), RuntimeError> {
    if runtime.is_job_pending() {
        Err(RuntimeError::AsyncUnsupported)
    } else {
        Ok(())
    }
}

fn check_deadline(deadline: Instant) -> Result<(), RuntimeError> {
    if Instant::now() >= deadline {
        Err(RuntimeError::DeadlineExceeded)
    } else {
        Ok(())
    }
}

fn current_deadline(original: Instant, state: &EvaluationState) -> Instant {
    state
        .resumed_deadline
        .lock()
        .ok()
        .and_then(|v| *v)
        .unwrap_or(original)
}

fn classify_error(
    deadline: Instant,
    state: &EvaluationState,
    fallback: RuntimeError,
) -> RuntimeError {
    if state.interrupted.load(Ordering::Relaxed)
        || Instant::now() >= current_deadline(deadline, state)
    {
        RuntimeError::DeadlineExceeded
    } else if state.output_too_large.load(Ordering::Relaxed) {
        RuntimeError::OutputTooLarge
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests;
