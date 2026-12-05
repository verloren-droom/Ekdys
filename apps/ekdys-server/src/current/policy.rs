use super::*;
#[derive(Clone, Copy)]
pub(super) struct FilePolicy;
impl Policy for FilePolicy {
    fn invalid_target(self) -> &'static str {
        "current_invalid_target"
    }
    fn unavailable(self) -> &'static str {
        "current_unavailable"
    }
    fn busy(self) -> &'static str {
        "current_busy"
    }
    fn failed(self, cleaned: bool, unknown: bool) -> &'static str {
        match (cleaned, unknown) {
            (true, false) => "current_write_failed",
            (true, true) => "current_commit_unknown",
            (false, false) => "current_cleanup_failed",
            (false, true) => "current_unknown_cleanup_failed",
        }
    }
    fn already_exists(self) -> &'static str {
        "current_exists"
    }
    fn read_error(self, error: ReadFailure) -> &'static str {
        match error {
            ReadFailure::Permissions => "current_permissions",
            ReadFailure::InvalidTarget => "current_invalid_target",
            ReadFailure::TooLarge | ReadFailure::InvalidEncoding => "current_record_invalid",
            ReadFailure::EntryUnavailable | ReadFailure::Unavailable => "current_unavailable",
        }
    }
    fn max_bytes(self) -> usize {
        CIPHERTEXT_BYTES
    }
    fn validate_write(self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.len() != CIPHERTEXT_BYTES
            || !bytes
                .iter()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        {
            Err("current_record_invalid")
        } else {
            Ok(())
        }
    }
    fn exact_directory_mode(self) -> bool {
        true
    }
}
