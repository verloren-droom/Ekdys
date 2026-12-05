//! Fixed failure information for host callers, without resource owners.

use ekdys_executor::{DeadlineReport, ExecutorError};
use serde::Serialize;
use std::{
    fmt,
    io::{self, Write},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CallError {
    code: &'static str,
    deadline_report: Option<DeadlineReport>,
}

impl CallError {
    /// Write the public code and optional bounded worker progress to the caller's diagnostic stream.
    pub fn write_diagnostic(self, mut output: impl Write) -> io::Result<()> {
        writeln!(output, "{self}")?;
        if let Some(report) = self.deadline_report {
            write!(output, "worker_deadline ")?;
            serde_json::to_writer(&mut output, &report).map_err(io::Error::other)?;
            writeln!(output)?;
        }
        output.flush()
    }

    pub fn code(self) -> &'static str {
        self.code
    }

    pub fn deadline_report(self) -> Option<DeadlineReport> {
        self.deadline_report
    }
}

impl From<&'static str> for CallError {
    fn from(code: &'static str) -> Self {
        Self {
            code,
            deadline_report: None,
        }
    }
}

impl From<ExecutorError> for CallError {
    fn from(error: ExecutorError) -> Self {
        Self {
            code: error.code(),
            deadline_report: match error {
                ExecutorError::DeadlineExceeded(report) => Some(report),
                _ => None,
            },
        }
    }
}

impl fmt::Display for CallError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code)
    }
}

impl std::error::Error for CallError {}

#[cfg(test)]
mod tests;
