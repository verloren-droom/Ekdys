use super::RECORD_CHARS;
use ekdys_private::publication::{Policy, ReadFailure};
#[derive(Clone, Copy)]
pub(super) struct RegistryPolicy;
impl Policy for RegistryPolicy {
    fn invalid_target(self) -> &'static str {
        "server_registry_target_invalid"
    }
    fn unavailable(self) -> &'static str {
        "server_registry_unavailable"
    }
    fn busy(self) -> &'static str {
        "server_registry_busy"
    }
    fn failed(self, cleanup: bool, unknown: bool) -> &'static str {
        match (cleanup, unknown) {
            (true, false) => "server_registry_failed",
            (false, false) => "server_registry_cleanup_failed",
            (true, true) => "server_registry_unknown",
            (false, true) => "server_registry_unknown_cleanup_failed",
        }
    }
    fn already_exists(self) -> &'static str {
        "server_registry_exists"
    }
    fn read_error(self, error: ReadFailure) -> &'static str {
        match error {
            ReadFailure::Permissions => "server_registry_permissions",
            ReadFailure::TooLarge | ReadFailure::InvalidEncoding => "server_registry_invalid",
            ReadFailure::InvalidTarget => self.invalid_target(),
            _ => self.unavailable(),
        }
    }
    fn max_bytes(self) -> usize {
        RECORD_CHARS
    }
    fn validate_write(self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.len() == RECORD_CHARS {
            Ok(())
        } else {
            Err("server_registry_invalid")
        }
    }
}
