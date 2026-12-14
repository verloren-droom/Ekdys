use super::Decisions;
use std::path::Path;

pub(super) fn with_decisions<T>(
    _: &Path,
    _: impl FnOnce(&dyn Decisions) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    Err("gui_permission_state_unavailable")
}
