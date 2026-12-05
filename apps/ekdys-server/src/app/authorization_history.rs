//! Read-only history verification uses the selected protected startup authority.
//! It never starts a Host, unseals a storage reference or opens a database.

use super::{protected_credentials::ProtectedInput, write_stdout};
use ekdys_server::{
    authorization::state::{
        AuthorizationStateStore, MAX_HISTORY_ARCHIVES, validate_history_locations,
    },
    bootstrap::provider::{StartupKeyPurpose, StartupProviderTrust},
    bootstrap::publication::load_configuration,
};
use std::{ffi::OsString, path::Path};

const USAGE: &str = concat!(
    "usage: ekdys-server --verify-authorization-history ",
    "--startup-provider PUBLIC_KEY ",
    "--startup-credentials FILE HASH ID STATE CONFIG CHECKPOINT [ARCHIVE ...]\n",
    "ARCHIVE: complete predecessors, newest to oldest; one private directory; at most 256.\n",
    "stdin after startup_provider_request: signed Maintenance response (purpose4), exactly 192 bytes and EOF.\n",
    "stdout: authorization_history_verified REVISION ARCHIVES EVENTS CURRENT_HASH\n",
    "Read-only; selected independent current hash required; no database or runtime grants.",
);

pub(super) fn offline_command(
    arguments: &[OsString],
    provider: Option<StartupProviderTrust>,
) -> Option<Result<(), &'static str>> {
    if matches!(arguments, [mode] if mode == "--help-authorization-history") {
        return Some(write_stdout(format_args!("{USAGE}\n")));
    }
    arguments
        .first()
        .filter(|mode| *mode == "--verify-authorization-history")
        .map(|_| verify(arguments, provider))
}

fn verify(
    arguments: &[OsString],
    provider: Option<StartupProviderTrust>,
) -> Result<(), &'static str> {
    let [
        _,
        source,
        credentials,
        hash,
        deployment,
        state,
        configuration,
        checkpoint,
        archives @ ..,
    ] = arguments
    else {
        return Err(USAGE);
    };
    if source != "--startup-credentials" {
        return Err(USAGE);
    }
    if archives.len() > MAX_HISTORY_ARCHIVES {
        return Err("authorization_history_capacity");
    }
    let credentials_path = Path::new(credentials);
    let source = ProtectedInput::parse(
        credentials_path,
        hash,
        deployment,
        StartupKeyPurpose::Maintenance,
        provider,
    )?;
    let state = Path::new(state);
    let configuration = Path::new(configuration);
    let checkpoint = Path::new(checkpoint);
    let archives: Vec<_> = archives.iter().map(Path::new).collect();
    // Public location and count failures precede the secret frame. Loading the
    // snapshot retains the original configuration/checkpoint/state separation.
    validate_history_locations(
        &archives,
        &[state, configuration, checkpoint, credentials_path],
    )?;
    let credentials = source.load(configuration, checkpoint, state, true, false)?;
    let (trust, state_id, state_hash, key, _storage) = credentials.into_parts();
    let bootstrap = load_configuration(configuration, checkpoint, &trust)?;
    if bootstrap.authorization_state_id() != Some(state_id) {
        return Err("startup_credentials_state_mismatch");
    }
    let binding = bootstrap
        .authorization_state_binding()
        .ok_or("unexpected_authorization_state")?;
    let _configuration = bootstrap.unlock_authorization(&key)?;
    let mut store = AuthorizationStateStore::load(state, &state_hash, &key, &binding)?;
    let receipt = store.verify_history(&key, &archives)?;
    // A failed read-only receipt has no unknown-commit or mutation semantics.
    write_stdout(format_args!(
        "authorization_history_verified {} {} {} {}\n",
        receipt.revision(),
        receipt.archive_count(),
        receipt.events(),
        receipt.hash(),
    ))
}
