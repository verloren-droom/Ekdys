//! Explicit offline publication; no source discovery or automatic recovery.

use super::{USAGE, protected_credentials::read_key, write_stdout};
use ekdys_server::{
    bootstrap::provider::{StartupKeyPurpose, StartupKeyRequest, StartupProviderTrust},
    bootstrap::snapshot::StartupStoragePublication,
};
use std::{ffi::OsString, path::Path};

pub(super) fn command(
    arguments: &[OsString],
    provider: Option<StartupProviderTrust>,
) -> Result<(), &'static str> {
    let [
        mode,
        current,
        old_hash,
        candidate,
        new_hash,
        deployment,
        state,
        configuration,
        checkpoint,
    ] = arguments
    else {
        return Err(USAGE);
    };
    if mode != "--publish-startup-storage" {
        return Err(USAGE);
    }
    let publication = StartupStoragePublication::new(
        old_hash
            .to_str()
            .ok_or("invalid_startup_credentials_hash")?,
        new_hash
            .to_str()
            .ok_or("invalid_startup_credentials_hash")?,
        deployment
            .to_str()
            .ok_or("invalid_startup_credentials_deployment")?,
    )?;
    StartupStoragePublication::validate_location(
        Path::new(current),
        Path::new(candidate),
        Path::new(state),
        Path::new(configuration),
        Path::new(checkpoint),
    )?;
    let request = StartupKeyRequest::from_hex(
        StartupKeyPurpose::Maintenance,
        new_hash
            .to_str()
            .ok_or("invalid_startup_credentials_hash")?,
        deployment
            .to_str()
            .ok_or("invalid_startup_credentials_deployment")?,
        provider.ok_or("startup_provider_trust_required")?,
    )?;
    let wrapping_key = read_key(request, true)?;
    let hash = publication.publish(
        Path::new(current),
        Path::new(candidate),
        Path::new(state),
        Path::new(configuration),
        Path::new(checkpoint),
        &wrapping_key,
    )?;
    write_stdout(format_args!("startup_storage_published {hash}\n"))
        .map_err(|_| "startup_credentials_unknown")
}
