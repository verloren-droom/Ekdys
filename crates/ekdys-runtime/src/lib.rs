//! Worker-side execution contract shared by trusted interpreter adapters.

mod error;
mod resources;

use ekdys_core::{JsonText, JsonTextRef};
pub use error::RuntimeError;
pub use resources::ResourceBundle;
use std::time::{Duration, Instant};

/// Per-invocation budgets, supplied by the trusted host rather than the plugin.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub memory_bytes: usize,
    pub stack_bytes: usize,
    pub timeout: Duration,
    pub max_source_bytes: usize,
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
}

/// A backend runs one invocation and returns owned, validated JSON.
pub type Backend = fn(Invocation<'_>) -> Result<JsonText, RuntimeError>;
pub type PeerExchange = Box<dyn FnOnce(&str) -> Result<String, &'static str>>;

pub struct Invocation<'a> {
    source: &'a str,
    input: JsonTextRef<'a>,
    limits: Limits,
    pub resources: Option<ResourceBundle>,
    pub exchange: Option<PeerExchange>,
    deadline: Instant,
}

impl<'a> Invocation<'a> {
    pub fn new(
        source: &'a str,
        input: JsonTextRef<'a>,
        limits: Limits,
    ) -> Result<Self, RuntimeError> {
        let deadline = limits.deadline(source, input.as_str())?;
        Ok(Self {
            source,
            input,
            limits,
            resources: None,
            exchange: None,
            deadline,
        })
    }

    /// The adapter enforces limits while executing; check the delivery budget again at the boundary.
    pub fn execute(self, backend: Backend) -> Result<JsonText, RuntimeError> {
        let max = self.limits.max_output_bytes;
        let output = backend(self)?;
        if output.len() > max {
            return Err(RuntimeError::OutputTooLarge);
        }
        Ok(output)
    }

    pub fn source(&self) -> &'a str {
        self.source
    }

    pub fn input(&self) -> JsonTextRef<'a> {
        self.input
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }
}

impl Limits {
    fn deadline(self, source: &str, input: &str) -> Result<Instant, RuntimeError> {
        if self.memory_bytes == 0
            || self.stack_bytes == 0
            || self.timeout.is_zero()
            || self.max_source_bytes == 0
            || self.max_input_bytes == 0
            || self.max_output_bytes == 0
        {
            return Err(RuntimeError::InvalidLimits);
        }
        let deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or(RuntimeError::InvalidLimits)?;
        if source.len() > self.max_source_bytes {
            return Err(RuntimeError::SourceTooLarge);
        }
        if input.len() > self.max_input_bytes {
            return Err(RuntimeError::InputTooLarge);
        }
        Ok(deadline)
    }
}

/// Convenience for synchronous callers with raw JSON. Validation time is charged to this invocation.
pub fn evaluate(
    backend: Backend,
    source: &str,
    input: &str,
    limits: Limits,
) -> Result<String, RuntimeError> {
    let deadline = limits.deadline(source, input)?;
    let input = JsonTextRef::new(input).map_err(|_| RuntimeError::InvalidInput)?;
    Invocation {
        source,
        input,
        limits,
        resources: None,
        exchange: None,
        deadline,
    }
    .execute(backend)
    .map(JsonText::into_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_uses_validated_json_and_the_common_output_limit() {
        fn echo(call: Invocation<'_>) -> Result<JsonText, RuntimeError> {
            Ok(call.input().to_owned())
        }
        let limits = Limits {
            memory_bytes: 4096,
            stack_bytes: 1024,
            timeout: Duration::from_secs(1),
            max_source_bytes: 64,
            max_input_bytes: 64,
            max_output_bytes: 4,
        };
        assert_eq!(
            evaluate(echo, "", "false", limits),
            Err(RuntimeError::OutputTooLarge)
        );
        assert_eq!(evaluate(echo, "", "true", limits).unwrap(), "true");
    }
}
