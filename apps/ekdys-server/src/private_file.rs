//! Server-specific error and size policies for shared private-file transactions.
use crate::bootstrap::credentials::MAX_BOOTSTRAP_BYTES;
use ekdys_private::publication::{Policy, ReadFailure};
#[cfg(any(feature = "sqlcipher", target_os = "linux", test))]
use std::{fs::File, path::Path};
mod target;
pub(crate) use target::Target;
#[cfg(any(feature = "sqlcipher", target_os = "linux", test))]
pub(crate) fn open_directory(path: &Path, role: Role) -> Result<File, &'static str> {
    ekdys_private::publication::open_directory(path, role)
}
pub(crate) const MAX_CHECKPOINT_BYTES: usize = 512;
const MAX_AUTHORIZATION_STATE_BYTES: usize = 4096;
#[cfg(feature = "sqlcipher")]
pub(crate) const MAX_STORAGE_REFERENCE_BYTES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Accounts,
    UserDirectory,
    UserAttempts,
    UserAvatar,
    UserNickname,
    ProfilePolicy,
    FileTransferPolicy,
    RuntimePolicy,
    NetworkPolicy,
    Announcements,
    RegistrationApprovals,
    MailConfiguration,
    MailBudget,
    Configuration,
    Checkpoint,
    AuthorizationState,
    AuthorizationArchive,
    MediaArchive,
    StartupCredentials,
    ProviderRecord,
    #[cfg(any(target_os = "linux", test))]
    SystemCredentials,
    #[cfg(feature = "sqlcipher")]
    StorageReference,
}

impl Policy for Role {
    fn invalid_target(self) -> &'static str {
        match self {
            Self::Accounts
            | Self::UserDirectory
            | Self::UserAttempts
            | Self::UserAvatar
            | Self::ProfilePolicy
            | Self::FileTransferPolicy
            | Self::RuntimePolicy
            | Self::NetworkPolicy
            | Self::UserNickname
            | Self::Announcements
            | Self::RegistrationApprovals
            | Self::MailConfiguration
            | Self::MailBudget => "account_invalid_target",
            Self::Configuration => "credential_publication_invalid_target",
            Self::Checkpoint => "credential_checkpoint_invalid_target",
            Self::AuthorizationState => "authorization_state_invalid_target",
            Self::AuthorizationArchive => "authorization_archive_invalid_target",
            Self::MediaArchive => "user_media_archive_invalid_target",
            Self::StartupCredentials => "startup_credentials_invalid_target",
            Self::ProviderRecord => "provider_record_invalid_target",
            #[cfg(any(target_os = "linux", test))]
            Self::SystemCredentials => "invalid_system_credentials_file",
            #[cfg(feature = "sqlcipher")]
            Self::StorageReference => "storage_reference_invalid_target",
        }
    }

    fn unavailable(self) -> &'static str {
        match self {
            Self::Accounts
            | Self::UserDirectory
            | Self::UserAttempts
            | Self::UserAvatar
            | Self::ProfilePolicy
            | Self::FileTransferPolicy
            | Self::RuntimePolicy
            | Self::NetworkPolicy
            | Self::UserNickname
            | Self::Announcements
            | Self::RegistrationApprovals
            | Self::MailConfiguration
            | Self::MailBudget => "account_unavailable",
            Self::Configuration => "credential_publication_unavailable",
            Self::Checkpoint => "credential_checkpoint_unavailable",
            Self::AuthorizationState => "authorization_state_unavailable",
            Self::AuthorizationArchive => "authorization_archive_unavailable",
            Self::MediaArchive => "user_media_archive_unavailable",
            Self::StartupCredentials => "startup_credentials_unavailable",
            Self::ProviderRecord => "provider_record_unavailable",
            #[cfg(any(target_os = "linux", test))]
            Self::SystemCredentials => "system_credentials_unavailable",
            #[cfg(feature = "sqlcipher")]
            Self::StorageReference => "storage_reference_unavailable",
        }
    }

    fn busy(self) -> &'static str {
        match self {
            Self::Accounts
            | Self::UserDirectory
            | Self::UserAttempts
            | Self::UserAvatar
            | Self::ProfilePolicy
            | Self::FileTransferPolicy
            | Self::RuntimePolicy
            | Self::NetworkPolicy
            | Self::UserNickname
            | Self::Announcements
            | Self::RegistrationApprovals
            | Self::MailConfiguration
            | Self::MailBudget => "account_busy",
            Self::AuthorizationState => "authorization_state_busy",
            Self::AuthorizationArchive => "authorization_archive_busy",
            Self::MediaArchive => "user_media_archive_busy",
            Self::StartupCredentials => "startup_credentials_busy",
            Self::ProviderRecord => "provider_record_busy",
            #[cfg(any(target_os = "linux", test))]
            Self::SystemCredentials => "system_credentials_busy",
            #[cfg(feature = "sqlcipher")]
            Self::StorageReference => "storage_reference_busy",
            Self::Configuration | Self::Checkpoint => "credential_publication_busy",
        }
    }

    fn failed(self, cleanup_succeeded: bool, unknown: bool) -> &'static str {
        match (self, cleanup_succeeded, unknown) {
            (Self::MediaArchive, true, false) => "user_media_archive_failed",
            (Self::MediaArchive, false, false) => "user_media_archive_cleanup_failed",
            (Self::MediaArchive, true, true) => "user_media_archive_unknown",
            (Self::MediaArchive, false, true) => "user_media_archive_unknown_cleanup_failed",
            (
                Self::Accounts
                | Self::UserDirectory
                | Self::UserAttempts
                | Self::UserAvatar
                | Self::ProfilePolicy
                | Self::FileTransferPolicy
                | Self::RuntimePolicy
                | Self::NetworkPolicy
                | Self::UserNickname
                | Self::Announcements
                | Self::RegistrationApprovals
                | Self::MailConfiguration
                | Self::MailBudget,
                true,
                false,
            ) => "account_failed",
            (
                Self::Accounts
                | Self::UserDirectory
                | Self::UserAttempts
                | Self::UserAvatar
                | Self::ProfilePolicy
                | Self::FileTransferPolicy
                | Self::RuntimePolicy
                | Self::NetworkPolicy
                | Self::UserNickname
                | Self::Announcements
                | Self::RegistrationApprovals
                | Self::MailConfiguration
                | Self::MailBudget,
                false,
                false,
            ) => "account_cleanup_failed",
            (
                Self::Accounts
                | Self::UserDirectory
                | Self::UserAttempts
                | Self::UserAvatar
                | Self::ProfilePolicy
                | Self::FileTransferPolicy
                | Self::RuntimePolicy
                | Self::NetworkPolicy
                | Self::UserNickname
                | Self::Announcements
                | Self::RegistrationApprovals
                | Self::MailConfiguration
                | Self::MailBudget,
                true,
                true,
            ) => "account_unknown",
            (
                Self::Accounts
                | Self::UserDirectory
                | Self::UserAttempts
                | Self::UserAvatar
                | Self::ProfilePolicy
                | Self::FileTransferPolicy
                | Self::RuntimePolicy
                | Self::NetworkPolicy
                | Self::UserNickname
                | Self::Announcements
                | Self::RegistrationApprovals
                | Self::MailConfiguration
                | Self::MailBudget,
                false,
                true,
            ) => "account_unknown_cleanup_failed",
            (Self::AuthorizationState, true, false) => "authorization_state_failed",
            (Self::AuthorizationState, false, false) => "authorization_state_cleanup_failed",
            (Self::AuthorizationState, true, true) => "authorization_state_unknown",
            (Self::AuthorizationState, false, true) => "authorization_state_unknown_cleanup_failed",
            (Self::AuthorizationArchive, true, false) => "authorization_archive_failed",
            (Self::AuthorizationArchive, false, false) => "authorization_archive_cleanup_failed",
            (Self::AuthorizationArchive, true, true) => "authorization_archive_unknown",
            (Self::AuthorizationArchive, false, true) => {
                "authorization_archive_unknown_cleanup_failed"
            }
            (Self::StartupCredentials, true, false) => "startup_credentials_failed",
            (Self::StartupCredentials, false, false) => "startup_credentials_cleanup_failed",
            (Self::StartupCredentials, true, true) => "startup_credentials_unknown",
            (Self::StartupCredentials, false, true) => "startup_credentials_unknown_cleanup_failed",
            (Self::ProviderRecord, true, false) => "provider_record_failed",
            (Self::ProviderRecord, false, false) => "provider_record_cleanup_failed",
            (Self::ProviderRecord, true, true) => "provider_record_unknown",
            (Self::ProviderRecord, false, true) => "provider_record_unknown_cleanup_failed",
            #[cfg(any(target_os = "linux", test))]
            (Self::SystemCredentials, true, false) => "system_credentials_failed",
            #[cfg(any(target_os = "linux", test))]
            (Self::SystemCredentials, false, false) => "system_credentials_cleanup_failed",
            #[cfg(any(target_os = "linux", test))]
            (Self::SystemCredentials, true, true) => "system_credentials_unknown",
            #[cfg(any(target_os = "linux", test))]
            (Self::SystemCredentials, false, true) => "system_credentials_unknown_cleanup_failed",
            #[cfg(feature = "sqlcipher")]
            (Self::StorageReference, true, false) => "storage_reference_failed",
            #[cfg(feature = "sqlcipher")]
            (Self::StorageReference, false, false) => "storage_reference_cleanup_failed",
            #[cfg(feature = "sqlcipher")]
            (Self::StorageReference, true, true) => "storage_reference_unknown",
            #[cfg(feature = "sqlcipher")]
            (Self::StorageReference, false, true) => "storage_reference_unknown_cleanup_failed",
            (_, true, false) => "credential_publication_failed",
            (_, false, false) => "credential_publication_cleanup_failed",
            (_, true, true) => "credential_publication_unknown",
            (_, false, true) => "credential_publication_unknown_cleanup_failed",
        }
    }

    fn already_exists(self) -> &'static str {
        match self {
            Self::Accounts
            | Self::UserDirectory
            | Self::UserAttempts
            | Self::UserAvatar
            | Self::ProfilePolicy
            | Self::FileTransferPolicy
            | Self::RuntimePolicy
            | Self::NetworkPolicy
            | Self::UserNickname
            | Self::Announcements
            | Self::RegistrationApprovals
            | Self::MailConfiguration
            | Self::MailBudget => "account_exists",
            Self::AuthorizationState => "authorization_state_exists",
            Self::AuthorizationArchive => "authorization_archive_exists",
            Self::MediaArchive => "user_media_archive_exists",
            Self::StartupCredentials => "startup_credentials_exists",
            Self::ProviderRecord => "provider_record_exists",
            #[cfg(any(target_os = "linux", test))]
            Self::SystemCredentials => "system_credentials_exists",
            #[cfg(feature = "sqlcipher")]
            Self::StorageReference => "storage_reference_exists",
            Self::Configuration | Self::Checkpoint => "credential_checkpoint_exists",
        }
    }

    fn read_error(self, error: ReadFailure) -> &'static str {
        match (self, error) {
            (Role::MediaArchive, ReadFailure::EntryUnavailable | ReadFailure::Unavailable) => {
                "user_media_archive_unavailable"
            }
            (Role::MediaArchive, ReadFailure::Permissions) => "user_media_archive_permissions",
            (Role::MediaArchive, ReadFailure::TooLarge | ReadFailure::InvalidEncoding) => {
                "user_media_archive_invalid"
            }
            (Role::Checkpoint, ReadFailure::EntryUnavailable | ReadFailure::Unavailable) => {
                "credential_checkpoint_unavailable"
            }
            (Role::Checkpoint, ReadFailure::TooLarge | ReadFailure::InvalidEncoding) => {
                "invalid_credential_checkpoint"
            }
            (
                Role::AuthorizationState,
                ReadFailure::EntryUnavailable | ReadFailure::Unavailable,
            ) => "authorization_state_unavailable",
            (Role::AuthorizationState, ReadFailure::Permissions) => {
                "authorization_state_permissions"
            }
            (Role::AuthorizationState, ReadFailure::TooLarge | ReadFailure::InvalidEncoding) => {
                "invalid_authorization_state"
            }
            (
                Role::AuthorizationArchive,
                ReadFailure::EntryUnavailable | ReadFailure::Unavailable,
            ) => "authorization_archive_unavailable",
            (Role::AuthorizationArchive, ReadFailure::Permissions) => {
                "authorization_archive_permissions"
            }
            (Role::AuthorizationArchive, ReadFailure::TooLarge | ReadFailure::InvalidEncoding) => {
                "invalid_authorization_archive"
            }
            (
                Role::StartupCredentials,
                ReadFailure::EntryUnavailable | ReadFailure::Unavailable,
            ) => "startup_credentials_unavailable",
            (Role::StartupCredentials, ReadFailure::Permissions) => {
                "startup_credentials_permissions"
            }
            (Role::StartupCredentials, ReadFailure::TooLarge | ReadFailure::InvalidEncoding) => {
                "invalid_startup_credentials"
            }
            (Role::ProviderRecord, ReadFailure::EntryUnavailable | ReadFailure::Unavailable) => {
                "provider_record_unavailable"
            }
            (Role::ProviderRecord, ReadFailure::Permissions) => "provider_record_permissions",
            (Role::ProviderRecord, ReadFailure::TooLarge | ReadFailure::InvalidEncoding) => {
                "invalid_provider_record"
            }
            #[cfg(any(target_os = "linux", test))]
            (Role::SystemCredentials, ReadFailure::EntryUnavailable | ReadFailure::Unavailable) => {
                "system_credentials_unavailable"
            }
            #[cfg(any(target_os = "linux", test))]
            (Role::SystemCredentials, ReadFailure::Permissions) => "system_credentials_permissions",
            #[cfg(any(target_os = "linux", test))]
            (Role::SystemCredentials, ReadFailure::TooLarge | ReadFailure::InvalidEncoding) => {
                "invalid_system_credentials_file"
            }
            #[cfg(feature = "sqlcipher")]
            (Role::StorageReference, ReadFailure::EntryUnavailable | ReadFailure::Unavailable) => {
                "storage_reference_unavailable"
            }
            #[cfg(feature = "sqlcipher")]
            (Role::StorageReference, ReadFailure::Permissions) => "storage_reference_permissions",
            #[cfg(feature = "sqlcipher")]
            (Role::StorageReference, ReadFailure::TooLarge | ReadFailure::InvalidEncoding) => {
                "invalid_storage_reference"
            }
            (
                Role::Accounts
                | Role::UserDirectory
                | Role::UserAttempts
                | Role::UserAvatar
                | Role::ProfilePolicy
                | Role::FileTransferPolicy
                | Role::RuntimePolicy
                | Role::NetworkPolicy
                | Role::UserNickname
                | Role::Announcements
                | Role::RegistrationApprovals
                | Role::MailConfiguration
                | Role::MailBudget,
                ReadFailure::EntryUnavailable | ReadFailure::Unavailable,
            ) => "account_unavailable",
            (
                Role::Accounts
                | Role::UserDirectory
                | Role::UserAttempts
                | Role::UserAvatar
                | Role::ProfilePolicy
                | Role::FileTransferPolicy
                | Role::RuntimePolicy
                | Role::NetworkPolicy
                | Role::UserNickname
                | Role::Announcements
                | Role::RegistrationApprovals
                | Role::MailConfiguration
                | Role::MailBudget,
                ReadFailure::Permissions,
            ) => "account_permissions",
            (
                Role::Accounts
                | Role::UserDirectory
                | Role::UserAttempts
                | Role::UserAvatar
                | Role::ProfilePolicy
                | Role::FileTransferPolicy
                | Role::RuntimePolicy
                | Role::NetworkPolicy
                | Role::UserNickname
                | Role::Announcements
                | Role::RegistrationApprovals
                | Role::MailConfiguration
                | Role::MailBudget,
                ReadFailure::TooLarge | ReadFailure::InvalidEncoding,
            ) => "account_invalid_record",
            (Role::Configuration, ReadFailure::Unavailable) => "credential_publication_failed",
            (Role::Configuration, ReadFailure::InvalidEncoding) => "invalid_file",
            _ => self.invalid_target(),
        }
    }
    fn max_bytes(self) -> usize {
        match self {
            Role::Accounts => crate::accounts::CIPHERTEXT_CHARS,
            Role::UserDirectory => crate::accounts::users::MAX_DIRECTORY_CIPHERTEXT_CHARS,
            Role::MediaArchive => crate::accounts::users::media_history::CIPHERTEXT_CHARS,
            Role::Announcements => crate::accounts::announcements::CIPHERTEXT_CHARS,
            Role::RegistrationApprovals => crate::accounts::registration::CIPHERTEXT_CHARS,
            Role::UserAvatar => crate::accounts::users::profile::AVATAR_CIPHERTEXT_CHARS,
            Role::FileTransferPolicy => (128 + 48) * 2,
            Role::RuntimePolicy => {
                (ekdys_peer::account::management::MAX_BYTES
                    + ekdys_private::envelope::OVERHEAD_BYTES)
                    * 2
            }
            Role::NetworkPolicy => (2048 + 48) * 2,
            Role::ProfilePolicy => (4096 + 48) * 2,
            Role::UserNickname => crate::accounts::users::profile::NICKNAME_CIPHERTEXT_CHARS,
            Role::UserAttempts => crate::accounts::users::budget::CIPHERTEXT_CHARS,
            Role::MailConfiguration => crate::accounts::mail::configuration::CIPHERTEXT_CHARS,
            Role::MailBudget => crate::accounts::mail::budget::CIPHERTEXT_CHARS,
            Role::Configuration => MAX_BOOTSTRAP_BYTES,
            Role::Checkpoint => MAX_CHECKPOINT_BYTES,
            Role::AuthorizationState | Role::AuthorizationArchive => MAX_AUTHORIZATION_STATE_BYTES,
            Role::StartupCredentials => crate::bootstrap::snapshot::CIPHERTEXT_CHARS,
            Role::ProviderRecord => crate::provider::record::CIPHERTEXT_CHARS,
            #[cfg(any(target_os = "linux", test))]
            Role::SystemCredentials => crate::provider::system::MAX_ENCRYPTED_BYTES as usize,
            #[cfg(feature = "sqlcipher")]
            Role::StorageReference => MAX_STORAGE_REFERENCE_BYTES,
        }
    }
    fn validate_write(self, bytes: &[u8]) -> Result<(), &'static str> {
        if matches!(self, Role::AuthorizationState | Role::AuthorizationArchive)
            && bytes.len() > MAX_AUTHORIZATION_STATE_BYTES
        {
            return Err(match self {
                Role::AuthorizationArchive => "invalid_authorization_archive",
                _ => "invalid_authorization_state",
            });
        }
        if matches!(self, Role::StartupCredentials)
            && bytes.len() > crate::bootstrap::snapshot::CIPHERTEXT_CHARS
        {
            return Err("invalid_startup_credentials");
        }
        if matches!(self, Role::ProviderRecord)
            && bytes.len() > crate::provider::record::CIPHERTEXT_CHARS
        {
            return Err("invalid_provider_record");
        }
        #[cfg(any(target_os = "linux", test))]
        if matches!(self, Role::SystemCredentials)
            && (bytes.is_empty()
                || bytes.len() as u64 > crate::provider::system::MAX_ENCRYPTED_BYTES)
        {
            return Err("invalid_system_credentials_file");
        }
        #[cfg(feature = "sqlcipher")]
        if matches!(self, Role::StorageReference) && bytes.len() > MAX_STORAGE_REFERENCE_BYTES {
            return Err("invalid_storage_reference");
        }
        if matches!(self, Role::Accounts) && bytes.len() != crate::accounts::CIPHERTEXT_CHARS {
            return Err("account_invalid_record");
        }
        if matches!(self, Role::MailConfiguration)
            && bytes.len() != crate::accounts::mail::configuration::CIPHERTEXT_CHARS
        {
            return Err(self.invalid_target());
        }
        if matches!(self, Role::MailBudget)
            && bytes.len() != crate::accounts::mail::budget::CIPHERTEXT_CHARS
        {
            return Err(self.invalid_target());
        }
        if matches!(self, Role::UserAttempts)
            && bytes.len() != crate::accounts::users::budget::CIPHERTEXT_CHARS
        {
            return Err("account_invalid_record");
        }
        if matches!(self, Role::MediaArchive)
            && bytes.len() != crate::accounts::users::media_history::CIPHERTEXT_CHARS
        {
            return Err("user_media_archive_invalid");
        }
        if matches!(self, Role::UserDirectory)
            && !crate::accounts::users::valid_directory_ciphertext_length(bytes.len())
        {
            return Err("account_invalid_record");
        }
        Ok(())
    }
    fn removal_errors(self) -> Option<(&'static str, &'static str)> {
        match self {
            Role::AuthorizationArchive => Some((
                "authorization_archive_permissions",
                "authorization_archive_unknown",
            )),
            Role::StartupCredentials => Some((
                "startup_credentials_permissions",
                "startup_credentials_unknown",
            )),
            Role::UserAvatar | Role::UserNickname => {
                Some(("account_permissions", "account_profile_deletion_unknown"))
            }
            _ => None,
        }
    }
    fn exact_directory_mode(self) -> bool {
        #[cfg(any(target_os = "linux", test))]
        if matches!(self, Self::SystemCredentials) {
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests;
