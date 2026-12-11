//! The authenticated control owner consumes a supplied key to authenticate the
//! selected reference and transfers only a DataKey to the actor. Database
//! ownership and authorization stay in the actor.

use super::*;
use ekdys_server::{
    bootstrap::snapshot::{self, StartupStorageUpdate, StorageUnlock},
    bootstrap::storage::{StorageReference, StorageReferencePlan},
};
use ekdys_storage::{Context, Limits};
use std::ffi::{OsStr, OsString};

const STORAGE_USAGE: &str = concat!(
    "usage: ekdys-server MODE REF DATABASE STORE_ID PLUGIN NAMESPACE MAX_RECORDS MAX_BYTES EPOCH\n",
    "MODE=--prepare-storage-reference | --confirm-storage-reference\n",
    "stdin: exactly 32 bytes of the independent wrapping root, then EOF\n",
    "Public metadata only; DATABASE is relative to REF's parent unless absolute.\n",
    "prepare creates a new sealed key/reference; confirm authenticates and syncs the existing plan.\n",
    "Retain the resulting hash independently before create storage; confirmation does not certify latest state.",
);

fn public_text(value: &OsStr) -> Result<&str, &'static str> {
    value.to_str().ok_or("invalid_storage_reference")
}

/// Explicit initialization handoff, separate from the pinned runtime reader.
/// No provider, current selection or Host permission is established here.
pub(super) fn offline_command(
    arguments: &[OsString],
    provider: Option<StartupProviderTrust>,
) -> Result<(), &'static str> {
    if matches!(arguments, [mode] if mode == "--help-storage") {
        return write_stdout(format_args!("{STORAGE_USAGE}\n"));
    }
    if arguments
        .first()
        .is_some_and(|mode| mode == "--update-startup-storage")
    {
        return update_startup_storage(arguments, provider);
    }
    let [
        mode,
        output,
        database,
        identifier,
        plugin,
        namespace,
        records,
        bytes,
        epoch,
    ] = arguments
    else {
        return Err(STORAGE_USAGE);
    };
    let prepare = match mode.to_str() {
        Some("--prepare-storage-reference") => true,
        Some("--confirm-storage-reference") => false,
        _ => return Err(STORAGE_USAGE),
    };
    let identifier = public_text(identifier)?;
    if identifier.len() != 32
        || !identifier
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("invalid_storage_reference");
    }
    let identifier = u128::from_str_radix(identifier, 16)
        .map_err(|_| "invalid_storage_reference")?
        .to_be_bytes();
    let records = public_text(records)?
        .parse()
        .map_err(|_| "invalid_storage_reference")?;
    let bytes = public_text(bytes)?
        .parse()
        .map_err(|_| "invalid_storage_reference")?;
    let epoch = public_text(epoch)?
        .parse()
        .map_err(|_| "invalid_storage_reference")?;
    let limits = Limits::new(records, bytes).map_err(|_| "invalid_storage_reference")?;
    let context = Context::new(
        identifier,
        public_text(plugin)?,
        public_text(namespace)?,
        limits,
    )
    .map_err(|_| "invalid_storage_reference")?;
    let plan = StorageReferencePlan::new(Path::new(database), context, epoch)?;
    StorageReferencePlan::validate_destination(Path::new(output))?;
    let root = read_authorization_key_bytes(true)?;
    let (hash, response) = if prepare {
        (
            plan.create(Path::new(output), root)?,
            "storage_reference_prepared",
        )
    } else {
        (
            plan.confirm(Path::new(output), root)?,
            "storage_reference_confirmed",
        )
    };
    write_stdout(format_args!("{response} {hash}\n")).map_err(|_| "storage_reference_unknown")
}

fn update_startup_storage(
    arguments: &[OsString],
    provider: Option<StartupProviderTrust>,
) -> Result<(), &'static str> {
    let [
        _,
        source,
        hash,
        deployment,
        destination,
        source_reference,
        target_reference,
        target_hash,
        plugin,
    ] = arguments
    else {
        return Err(USAGE);
    };
    let hash = hash.to_str().ok_or("invalid_startup_credentials_hash")?;
    let deployment = deployment
        .to_str()
        .ok_or("invalid_startup_credentials_deployment")?;
    let request = ekdys_server::bootstrap::provider::StartupKeyRequest::from_hex(
        ekdys_server::bootstrap::provider::StartupKeyPurpose::Maintenance,
        hash,
        deployment,
        provider.ok_or("startup_provider_trust_required")?,
    )?;
    let update = StartupStorageUpdate::new(
        Path::new(source_reference),
        Path::new(target_reference),
        target_hash
            .to_str()
            .ok_or("invalid_storage_reference_hash")?,
        plugin.to_str().ok_or("invalid_storage_reference")?,
    )?;
    let wrapping_key = super::protected_credentials::read_key(request, false)?;
    let target_root = read_authorization_key_bytes(true)?;
    let hash = snapshot::update_storage(
        Path::new(source),
        hash,
        deployment,
        Path::new(destination),
        update,
        &wrapping_key,
        target_root,
    )?;
    write_stdout(format_args!("startup_storage_updated {hash}\n"))
        .map_err(|_| "startup_credentials_unknown")
}

#[derive(Default)]
pub(super) struct References {
    pub source: Option<StorageReference>,
    pub copy: Option<StorageReference>,
    pub unlock: Option<StorageUnlock>,
    pub provider: Option<StartupProviderTrust>,
}

pub(super) fn response<I: InputSource>(
    command: &str,
    references: &References,
    input: &mut ControlInput<I>,
    owners: &[I::Owner<'_>],
    control: &ControlSender,
) -> Result<String, &'static str> {
    let (reference, missing) = match command {
        "create storage" | "open storage" | "unlock storage" => {
            (references.source.as_ref(), "storage_reference_required")
        }
        "copy storage" | "backup storage" | "handoff storage" => {
            (references.copy.as_ref(), "storage_copy_reference_required")
        }
        _ => return Err("invalid_control"),
    };
    let Some(reference) = reference else {
        return Ok(format!("control_rejected {missing}"));
    };
    // A controller sends binary bytes only after this successfully flushed
    // prompt. The same input owner also handles already-prefetched bytes.
    let protected = references.unlock.as_ref().filter(|_| {
        matches!(
            command,
            "create storage" | "open storage" | "unlock storage"
        )
    });
    input.require_secret_source().map_err(|code| {
        if protected.is_some() {
            provider_input_error(code)
        } else {
            code
        }
    })?;
    let prompt = if protected.is_some() {
        "storage_provider_required"
    } else {
        "storage_root_required"
    };
    write_stdout(format_args!("{prompt}\n"))?;
    let key = match protected {
        Some(unlock) => {
            let request = unlock.provider_request(
                references
                    .provider
                    .ok_or("startup_provider_trust_required")?,
            )?;
            super::protected_credentials::write_request(&request)?;
            let response = input
                .read_secret_frame::<{ ekdys_server::bootstrap::provider::RESPONSE_BYTES }>(owners)
                .map_err(provider_input_error)?
                .ok_or("background_owner_exited")?;
            request
                .accept(response)
                .and_then(|key| reference.unseal_credentials(unlock, &key))
        }
        None => {
            let root = input
                .read_secret_frame::<32>(owners)?
                .ok_or("background_owner_exited")?;
            reference.unseal(root)
        }
    };
    let key = match key {
        Ok(key) => key,
        Err(code) => return Ok(format!("control_rejected {code}")),
    };
    let action = match command {
        "create storage" => ControlAction::CreateStorage {
            path: reference.database_path().to_owned(),
            context: reference.context().clone(),
            key,
        },
        "open storage" => ControlAction::OpenStorage {
            path: reference.database_path().to_owned(),
            context: reference.context().clone(),
            key,
        },
        "unlock storage" => ControlAction::UnlockStorage(key),
        "copy storage" => ControlAction::CopyStorage {
            path: reference.database_path().to_owned(),
            key,
        },
        "backup storage" => ControlAction::BackupStorage {
            path: reference.database_path().to_owned(),
            key,
        },
        "handoff storage" => ControlAction::HandoffStorage {
            path: reference.database_path().to_owned(),
            key,
        },
        _ => return Err("invalid_control"),
    };
    // No retry after enqueue: a lost or late reply may follow an applied key.
    // Propagation ends supervision, then joins the original background owners.
    actor_response(action, control, Instant::now() + CONTROL_REPLY_TIMEOUT)
}

// The shared input owner retains its raw-root diagnostics; the protected adapter
// exposes one consistent provider protocol without duplicating that reader.
fn provider_input_error(code: &'static str) -> &'static str {
    match code {
        "storage_root_requires_pipe" => "startup_provider_requires_pipe",
        "storage_root_unavailable" => "startup_provider_unavailable",
        "invalid_storage_root" => "invalid_startup_provider_response",
        _ => code,
    }
}
