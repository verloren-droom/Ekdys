use super::RECORD_CHARS;
use ekdys_private::publication::{Policy, ReadFailure};
#[derive(Clone, Copy)]
pub(super) struct PairingPolicy;
impl Policy for PairingPolicy {
    fn invalid_target(self) -> &'static str {
        "peer_pairing_target_invalid"
    }
    fn unavailable(self) -> &'static str {
        "peer_pairing_unavailable"
    }
    fn busy(self) -> &'static str {
        "peer_pairing_busy"
    }
    fn failed(self, cleanup: bool, unknown: bool) -> &'static str {
        match (cleanup, unknown) {
            (true, false) => "peer_pairing_failed",
            (false, false) => "peer_pairing_cleanup_failed",
            (true, true) => "peer_pairing_unknown",
            (false, true) => "peer_pairing_unknown_cleanup_failed",
        }
    }
    fn already_exists(self) -> &'static str {
        "peer_pairing_exists"
    }
    fn read_error(self, e: ReadFailure) -> &'static str {
        match e {
            ReadFailure::Permissions => "peer_pairing_permissions",
            ReadFailure::TooLarge | ReadFailure::InvalidEncoding => "peer_pairing_invalid",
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
            Err("peer_pairing_invalid")
        }
    }
}
