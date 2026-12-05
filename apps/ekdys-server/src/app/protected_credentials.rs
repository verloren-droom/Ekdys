//! Shared protected credential input; configuration and state stay with their owners.

use super::{SecretInput, read_secret_input, write_stdout};
use ekdys_server::{
    authorization::sealed::AuthorizationKey,
    bootstrap::provider::{
        RESPONSE_BYTES, StartupKeyPurpose, StartupKeyRequest, StartupProviderTrust,
    },
    bootstrap::snapshot::{self, StartupCredentials},
};
use std::{ffi::OsStr, path::Path};

/// Shared snapshot preparation stops before configuration or state loading.
/// Normal startup keeps its existing later gates and key/proof framing.
pub(super) struct ProtectedInput<'a> {
    path: &'a Path,
    hash: &'a str,
    deployment: &'a str,
    request: StartupKeyRequest,
}

impl<'a> ProtectedInput<'a> {
    pub(super) fn parse(
        path: &'a Path,
        hash: &'a OsStr,
        deployment: &'a OsStr,
        purpose: StartupKeyPurpose,
        provider: Option<StartupProviderTrust>,
    ) -> Result<Self, &'static str> {
        let hash = hash.to_str().ok_or("invalid_startup_credentials_hash")?;
        let deployment = deployment
            .to_str()
            .ok_or("invalid_startup_credentials_deployment")?;
        let request = StartupKeyRequest::from_hex(
            purpose,
            hash,
            deployment,
            provider.ok_or("startup_provider_trust_required")?,
        )?;
        Ok(Self {
            path,
            hash,
            deployment,
            request,
        })
    }

    pub(super) fn load(
        self,
        configuration: &Path,
        checkpoint: &Path,
        state: &Path,
        require_eof: bool,
        prompt_key: bool,
    ) -> Result<StartupCredentials, &'static str> {
        snapshot::validate_location(self.path, configuration, checkpoint, state)?;
        ekdys_server::authorization::state::validate_location(state, configuration, checkpoint)?;
        if prompt_key {
            write_stdout(format_args!("startup_provider_required\n"))?;
        }
        let wrapping_key = read_key(self.request, require_eof)?;
        StartupCredentials::load(self.path, self.hash, self.deployment, &wrapping_key)
    }
}

/// The original pipe reader owns the entire secret frame; only an accepted,
/// purpose-bound response can yield the temporary key used by the snapshot owner.
pub(super) fn read_key(
    request: StartupKeyRequest,
    require_eof: bool,
) -> Result<AuthorizationKey, &'static str> {
    write_request(&request)?;
    request.accept(read_secret_input::<RESPONSE_BYTES>(
        require_eof,
        SecretInput::StartupProvider,
    )?)
}

/// Public fresh request metadata must be delivered before reading a secret.
pub(super) fn write_request(request: &StartupKeyRequest) -> Result<(), &'static str> {
    write_stdout(format_args!(
        "startup_provider_request {}\n",
        request.to_hex(),
    ))
}
