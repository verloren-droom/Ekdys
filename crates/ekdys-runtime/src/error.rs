use std::fmt;

/// Errors deliberately omit interpreter exceptions, source text and input values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeError {
    InvalidLimits,
    SourceTooLarge,
    InputTooLarge,
    InvalidInput,
    BackendUnavailable,
    Initialization,
    Script,
    MissingHandler,
    AsyncUnsupported,
    OutputTooLarge,
    InvalidOutput,
    DeadlineExceeded,
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidLimits => "invalid runtime limits",
            Self::SourceTooLarge => "plugin source exceeds limit",
            Self::InputTooLarge => "plugin input exceeds limit",
            Self::InvalidInput => "plugin input is not supported JSON",
            Self::BackendUnavailable => "no backend for the declared plugin entry",
            Self::Initialization => "plugin runtime initialization failed",
            Self::Script => "plugin execution failed",
            Self::MissingHandler => "plugin handler is missing",
            Self::AsyncUnsupported => "asynchronous result is unsupported for this invocation",
            Self::OutputTooLarge => "plugin output exceeds limit",
            Self::InvalidOutput => "plugin output is not supported JSON",
            Self::DeadlineExceeded => "plugin execution exceeded deadline",
        };
        f.write_str(message)
    }
}

impl std::error::Error for RuntimeError {}

impl RuntimeError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidLimits => "invalid_limits",
            Self::SourceTooLarge => "source_too_large",
            Self::InputTooLarge => "input_too_large",
            Self::InvalidInput => "invalid_input",
            Self::BackendUnavailable => "runtime_backend_unavailable",
            Self::Initialization => "runtime_initialization",
            Self::Script => "script_execution",
            Self::MissingHandler => "missing_handler",
            Self::AsyncUnsupported => "async_unsupported",
            Self::OutputTooLarge => "output_too_large",
            Self::InvalidOutput => "invalid_output",
            Self::DeadlineExceeded => "deadline_exceeded",
        }
    }
}
