//! Explicit retirement of one independently selected local snapshot, after its
//! replacement Recovery and the actual current startup state are authenticated.

use super::{protected_credentials::read_key, read_authorization_key_bytes, write_stdout};
use ekdys_server::{
    bootstrap::provider::{StartupKeyPurpose, StartupKeyRequest, StartupProviderTrust},
    bootstrap::snapshot::StartupSnapshotRetirement,
};
use std::{ffi::OsString, path::Path};

const USAGE: &str = concat!(
    "usage: ekdys-server --retire-startup-snapshot --startup-provider PUBLIC_KEY SOURCE HASH ID ",
    "REPLACEMENT NEW_HASH OBSOLETE OLD_HASH STATE CONFIG CHECKPOINT\n",
    "stdin after startup_provider_request: signed Maintenance provider192 for SOURCE, replacement recovery root32, EOF.\n",
    "Prepare and independently retain the replacement Recovery and its hash first.\n",
    "Authenticate current SOURCE and equivalent replacement; sync before local removal.\n",
    "OLD_HASH must be independently retained; the lost old root is not authenticated.\n",
    "stdout: startup_snapshot_retired OLD_HASH NEW_HASH\n",
    "Unknown: confirm identical inputs. Local removal does not revoke leaked keys or other copies.",
);

pub(super) fn offline_command(
    arguments: &[OsString],
    provider: Option<StartupProviderTrust>,
) -> Option<Result<(), &'static str>> {
    if matches!(arguments, [mode] if mode == "--help-startup-retirement") {
        return Some(write_stdout(format_args!("{USAGE}\n")));
    }
    arguments
        .first()
        .filter(|mode| *mode == "--retire-startup-snapshot")
        .map(|_| retire(arguments, provider))
}

fn retire(
    arguments: &[OsString],
    provider: Option<StartupProviderTrust>,
) -> Result<(), &'static str> {
    let [
        _,
        source,
        hash,
        deployment,
        replacement,
        new_hash,
        obsolete,
        old_hash,
        state,
        configuration,
        checkpoint,
    ] = arguments
    else {
        return Err(USAGE);
    };
    let hash = hash.to_str().ok_or("invalid_startup_credentials_hash")?;
    let new_hash = new_hash
        .to_str()
        .ok_or("invalid_startup_credentials_hash")?;
    let old_hash = old_hash
        .to_str()
        .ok_or("invalid_startup_credentials_hash")?;
    let deployment = deployment
        .to_str()
        .ok_or("invalid_startup_credentials_deployment")?;
    let retirement = StartupSnapshotRetirement::new(
        (Path::new(source), hash),
        (Path::new(replacement), new_hash),
        (Path::new(obsolete), old_hash),
        deployment,
    )?;
    let state = Path::new(state);
    let configuration = Path::new(configuration);
    let checkpoint = Path::new(checkpoint);
    retirement.validate_location(state, configuration, checkpoint)?;
    let request = StartupKeyRequest::from_hex(
        StartupKeyPurpose::Maintenance,
        hash,
        deployment,
        provider.ok_or("startup_provider_trust_required")?,
    )?;
    let wrapping_key = read_key(request, false)?;
    let recovery_root = read_authorization_key_bytes(true)?;
    retirement.retire(
        state,
        configuration,
        checkpoint,
        &wrapping_key,
        recovery_root,
    )?;
    // Once removal or its confirmation has succeeded, a lost receipt requires
    // explicit verification with these same external selections and roots.
    write_stdout(format_args!(
        "startup_snapshot_retired {old_hash} {new_hash}\n"
    ))
    .map_err(|_| "startup_credentials_unknown")
}
