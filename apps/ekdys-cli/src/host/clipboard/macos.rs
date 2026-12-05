//! A trusted native helper uses the existing bounded, cancellable process owner.
use super::{Backend, Control};
use ekdys_executor::{ExecutionReport, WorkerCommand};
use std::path::PathBuf;

pub struct MacosClipboard {
    helper: PathBuf,
}
impl MacosClipboard {
    /// Select the reviewed installed helper from trusted assembly, never from
    /// plugin output, PATH, an environment variable or a downloaded package.
    pub fn new(helper: PathBuf) -> Result<Self, &'static str> {
        if !helper.is_absolute() || !helper.is_file() {
            return Err("clipboard_unavailable");
        }
        Ok(Self { helper })
    }
}
impl Backend for MacosClipboard {
    fn exchange(&mut self, request: &str, control: &Control<'_>) -> Result<String, &'static str> {
        ekdys_executor::execute(
            WorkerCommand::new(&self.helper),
            "ekdys.clipboard.v1",
            request,
            control.remaining()?,
            control.cancellation(),
            &mut ExecutionReport::default(),
        )
        .map_err(|error| match error {
            ekdys_executor::ExecutorError::Cancelled => "clipboard_cancelled",
            ekdys_executor::ExecutorError::DeadlineExceeded(_) => "clipboard_deadline_exceeded",
            _ => "clipboard_unavailable",
        })
    }
}
