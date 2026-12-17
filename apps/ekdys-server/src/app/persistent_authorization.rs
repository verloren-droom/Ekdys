//! The trusted control owner coordinates external current-state handoff.
//! File commits never confer grants; only the original actor changes the Host.

use super::protected_credentials::ProtectedInput;
use super::*;
use ekdys_package::Package;
use ekdys_server::authorization::state::{
    AuthorizationStateStore, CIPHERTEXT_CHARS, MAX_HISTORY_ENTRIES, PermissionKey, StateCandidate,
};
use std::ffi::{OsStr, OsString};

fn state_hash(value: &OsStr) -> Result<&str, &'static str> {
    let hash = value.to_str().ok_or("invalid_authorization_state_hash")?;
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid_authorization_state_hash");
    }
    Ok(hash)
}

pub(super) struct StateArguments<'a> {
    pub path: &'a Path,
    pub hash: &'a str,
}

impl<'a> StateArguments<'a> {
    pub fn parse(
        parameters: &'a [OsString],
    ) -> Result<(Option<Self>, &'a [OsString]), &'static str> {
        if let [flag, path, hash, rest @ ..] = parameters
            && flag == "--authorization-state"
        {
            let hash = state_hash(hash)?;
            Ok((
                Some(Self {
                    path: Path::new(path),
                    hash,
                }),
                rest,
            ))
        } else {
            Ok((None, parameters))
        }
    }
}

/// Keys are borrowed from the sole control owner, never copied to the actor.
pub(super) struct PersistentAuthorization<'a> {
    pub store: AuthorizationStateStore,
    pub key: &'a AuthorizationKey,
    application: Vec<(Capability, PermissionKey)>,
    extension: Vec<(Capability, PermissionKey)>,
}

struct PreparedPermission {
    candidate: StateCandidate,
    approval: Option<ControlAction>,
}

pub(super) enum PermissionCommand {
    Approve(Capability),
    Revoke(Capability),
}

impl PermissionCommand {
    pub fn parse(command: &str) -> Option<Self> {
        match command {
            "approve app" => Some(Self::Approve(Capability::AppHandle)),
            "approve record read" => Some(Self::Approve(Capability::RecordRead)),
            "approve record write" => Some(Self::Approve(Capability::RecordWrite)),
            "approve storage read" => Some(Self::Approve(Capability::StorageRead)),
            "approve storage write" => Some(Self::Approve(Capability::StorageWrite)),
            "approve media" => Some(Self::Approve(Capability::MediaDecode)),
            "approve extension subscribe" => Some(Self::Approve(Capability::EventSubscribe)),
            "approve extension read" => Some(Self::Approve(Capability::EventRead)),
            "approve extension invoke" => Some(Self::Approve(Capability::AppInvoke)),
            "revoke app" => Some(Self::Revoke(Capability::AppHandle)),
            "revoke record read" => Some(Self::Revoke(Capability::RecordRead)),
            "revoke record write" => Some(Self::Revoke(Capability::RecordWrite)),
            "revoke storage read" => Some(Self::Revoke(Capability::StorageRead)),
            "revoke storage write" => Some(Self::Revoke(Capability::StorageWrite)),
            "revoke media" => Some(Self::Revoke(Capability::MediaDecode)),
            "revoke read" => Some(Self::Revoke(Capability::EventRead)),
            "revoke subscribe" => Some(Self::Revoke(Capability::EventSubscribe)),
            "revoke invoke" => Some(Self::Revoke(Capability::AppInvoke)),
            _ => None,
        }
    }

    pub fn revocation_action(&self) -> Result<ControlAction, &'static str> {
        let Self::Revoke(capability) = self else {
            return Err("authorization_permission_undeclared");
        };
        if application_capability(*capability) {
            return Ok(ControlAction::RevokeApplication(*capability));
        }
        let command = match capability {
            Capability::EventRead => "revoke read",
            Capability::EventSubscribe => "revoke subscribe",
            Capability::AppInvoke => "revoke invoke",
            _ => return Err("authorization_permission_undeclared"),
        };
        Ok(ControlAction::Command(command.into()))
    }
}

impl PersistentAuthorization<'_> {
    /// Reauthenticate the current file without publishing any decrypted choice.
    pub fn audit_response(&mut self) -> Result<String, &'static str> {
        self.store.verify_current(self.key)?;
        let state = self.store.state();
        Ok(format!(
            "authorization_audit {} {} {} {} {} {}",
            state.revision(),
            state.history().len(),
            MAX_HISTORY_ENTRIES,
            self.store.expected_hash(),
            state.base_revision(),
            state.previous_segment_hash(),
        ))
    }

    pub fn new<'a>(
        store: AuthorizationStateStore,
        key: &'a AuthorizationKey,
        application: &Package,
        extension: Option<&Package>,
    ) -> Result<PersistentAuthorization<'a>, &'static str> {
        let application = application
            .manifest()
            .permissions
            .iter()
            .map(|permission| {
                PermissionKey::for_package(application, permission.capability)
                    .map(|key| (permission.capability, key))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let extension = extension
            .into_iter()
            .flat_map(|package| {
                package
                    .manifest()
                    .permissions
                    .iter()
                    .map(move |permission| {
                        PermissionKey::for_package(package, permission.capability)
                            .map(|key| (permission.capability, key))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(PersistentAuthorization {
            store,
            key,
            application,
            extension,
        })
    }

    pub fn permission_response<I: InputSource>(
        &mut self,
        command: PermissionCommand,
        manifests: (&Manifest, Option<&Manifest>),
        input: &mut ControlInput<I>,
        owners: &[I::Owner<'_>],
        control: &ControlSender,
    ) -> Result<Option<String>, &'static str> {
        let (capability, approval) = match command {
            PermissionCommand::Approve(capability) => (capability, true),
            PermissionCommand::Revoke(capability) => (capability, false),
        };
        let (manifest, permission) = match declared_permission(manifests, capability) {
            Ok(target) => target,
            Err(code) => return Ok(Some(format!("control_rejected {code}"))),
        };
        if approval && self.store.state().locked() {
            return Ok(Some("control_rejected authorization_locked".into()));
        }
        let allow = if approval {
            let Some(consent) = request_permission(&manifest.name, permission, input, owners)?
            else {
                return Ok(None);
            };
            consent
        } else {
            false
        };
        let response = self.decide(capability, allow, input, owners, control)?;
        Ok(Some(if approval && !allow && response == "control_ok" {
            format!(
                "control_rejected {}",
                if application_capability(capability) {
                    "application_consent_denied"
                } else {
                    "extension_consent_denied"
                }
            )
        } else {
            response
        }))
    }

    pub fn transition<I: InputSource>(
        &mut self,
        locked: bool,
        input: &mut ControlInput<I>,
        owners: &[I::Owner<'_>],
        control: &ControlSender,
    ) -> Result<String, &'static str> {
        // Freeze first, including before an unlock proposal. Lost replies may
        // have taken effect; any error exits supervision, never compensates.
        require_actor_success("lock authorization", control)?;
        let candidate = self.store.prepare(locked, self.key)?;
        self.commit(candidate, input, owners)?;
        if !locked {
            require_actor_success("unlock authorization", control)?;
        }
        Ok("control_ok".into())
    }

    /// Persist one explicit administrator decision for the exact admitted
    /// package/permission. Saved Allow is never a permit or a startup approval.
    pub fn decide<I: InputSource>(
        &mut self,
        capability: Capability,
        allow: bool,
        input: &mut ControlInput<I>,
        owners: &[I::Owner<'_>],
        control: &ControlSender,
    ) -> Result<String, &'static str> {
        let prepared = match self.prepare_permission(capability, allow, control) {
            Ok(prepared) => prepared,
            Err("authorization_locked") => {
                return Ok("control_rejected authorization_locked".into());
            }
            Err(code) => return Err(code),
        };
        self.finish_permission(prepared, input, owners, control)
    }

    fn prepare_permission(
        &mut self,
        capability: Capability,
        allow: bool,
        control: &ControlSender,
    ) -> Result<PreparedPermission, &'static str> {
        let targets = if application_capability(capability) {
            &self.application
        } else {
            &self.extension
        };
        let target = targets
            .iter()
            .find(|(candidate, _)| *candidate == capability)
            .map(|(_, key)| *key)
            .ok_or("authorization_permission_undeclared")?;
        if allow && self.store.state().locked() {
            return Err("authorization_locked");
        }
        if !allow {
            let action = PermissionCommand::Revoke(capability).revocation_action()?;
            if actor_response(action, control, Instant::now() + CONTROL_REPLY_TIMEOUT)?
                != "control_ok"
            {
                return Err("authorization_state_actor_failed");
            }
        }
        let candidate = self.store.prepare_permission(target, allow, self.key)?;
        let approval = allow.then(|| {
            if application_capability(capability) {
                ControlAction::ApproveApplication(capability)
            } else {
                ControlAction::ApproveExtension(capability)
            }
        });
        Ok(PreparedPermission {
            candidate,
            approval,
        })
    }

    fn finish_permission<I: InputSource>(
        &mut self,
        prepared: PreparedPermission,
        input: &mut ControlInput<I>,
        owners: &[I::Owner<'_>],
        control: &ControlSender,
    ) -> Result<String, &'static str> {
        self.commit(prepared.candidate, input, owners)?;
        if let Some(action) = prepared.approval {
            // A known Host rejection does not undo a saved decision. A lost
            // actor reply is fatal: the grant may already have taken effect.
            actor_response(action, control, Instant::now() + CONTROL_REPLY_TIMEOUT)
        } else {
            Ok("control_ok".into())
        }
    }

    fn commit<I: InputSource>(
        &mut self,
        candidate: StateCandidate,
        input: &mut ControlInput<I>,
        owners: &[I::Owner<'_>],
    ) -> Result<(), &'static str> {
        write_stdout(format_args!(
            "authorization_state_prepared {} {} {} {}\n",
            self.store.expected_hash(),
            candidate.hash(),
            candidate.revision(),
            candidate.ciphertext(),
        ))?;
        // The authenticated controller must durably retain BOTH this ciphertext
        // and the prospective current hash independently before acknowledging.
        // Keep the state lifetime lease; no configuration/checkpoint lock is held.
        let confirmation = match input.read_line(owners)? {
            ControlRead::Line(line) => line,
            ControlRead::Eof => return Err("authorization_state_unconfirmed"),
            ControlRead::OwnerExited => return Err("background_owner_exited"),
        };
        if confirmation != format!("commit authorization {}", candidate.hash()) {
            return Err("authorization_state_unconfirmed");
        }
        self.store.commit(&candidate, self.key)?;
        Ok(())
    }
}

fn require_actor_success(command: &str, control: &ControlSender) -> Result<(), &'static str> {
    let response = actor_response(
        ControlAction::Command(command.into()),
        control,
        Instant::now() + CONTROL_REPLY_TIMEOUT,
    )?;
    if response == "control_ok" {
        Ok(())
    } else {
        Err("authorization_state_actor_failed")
    }
}

#[derive(Clone, Copy)]
enum OfflineOperation<'a> {
    Initialize,
    Recover {
        old: &'a str,
        new: &'a str,
    },
    Archive {
        hash: &'a str,
        path: &'a Path,
    },
    PrepareRotation {
        hash: &'a str,
        path: &'a Path,
    },
    CommitRotation {
        old: &'a str,
        new: &'a str,
        path: &'a Path,
    },
    TransferArchive {
        hash: &'a str,
        archive_hash: &'a str,
        source: &'a Path,
        destination: &'a Path,
    },
}

pub(super) fn offline_command(
    arguments: &[OsString],
    provider: Option<StartupProviderTrust>,
) -> Option<Result<(), &'static str>> {
    if let [mode, source, ..] = arguments
        && mode == "--recover-authorization-state"
        && source == "--startup-credentials"
    {
        return Some(recover_protected_state(arguments, provider));
    }
    let [
        mode,
        configuration,
        checkpoint,
        root,
        configuration_hash,
        path,
        remaining @ ..,
    ] = arguments
    else {
        return None;
    };
    let operation = match (mode.to_str(), remaining) {
        (Some("--initialize-authorization-state"), []) => Ok(OfflineOperation::Initialize),
        (Some("--recover-authorization-state"), [old, new]) => (|| {
            Ok(OfflineOperation::Recover {
                old: state_hash(old)?,
                new: state_hash(new)?,
            })
        })(),
        (Some("--archive-authorization-state"), [hash, archive]) => {
            state_hash(hash).map(|hash| OfflineOperation::Archive {
                hash,
                path: Path::new(archive),
            })
        }
        (Some("--prepare-authorization-rotation"), [hash, archive]) => {
            state_hash(hash).map(|hash| OfflineOperation::PrepareRotation {
                hash,
                path: Path::new(archive),
            })
        }
        (Some("--commit-authorization-rotation"), [old, new, archive]) => (|| {
            Ok(OfflineOperation::CommitRotation {
                old: state_hash(old)?,
                new: state_hash(new)?,
                path: Path::new(archive),
            })
        })(),
        (Some("--transfer-authorization-archive"), [hash, archive_hash, source, destination]) => {
            (|| {
                Ok(OfflineOperation::TransferArchive {
                    hash: state_hash(hash)?,
                    archive_hash: state_hash(archive_hash)?,
                    source: Path::new(source),
                    destination: Path::new(destination),
                })
            })()
        }
        _ => return None,
    };
    Some((|| {
        let operation = operation?;
        let root = root.to_str().ok_or("invalid_bootstrap_key")?;
        let hash = configuration_hash
            .to_str()
            .ok_or("invalid_configuration_hash")?;
        let trust = BootstrapTrust::from_hex(root, hash)?;
        let bootstrap =
            load_configuration(Path::new(configuration), Path::new(checkpoint), &trust)?;
        let binding = bootstrap
            .authorization_state_binding()
            .ok_or("unexpected_authorization_state")?;
        ekdys_server::authorization::state::validate_location(
            Path::new(path),
            Path::new(configuration),
            Path::new(checkpoint),
        )?;
        if let OfflineOperation::Archive { path: archive, .. }
        | OfflineOperation::PrepareRotation { path: archive, .. }
        | OfflineOperation::CommitRotation { path: archive, .. } = operation
        {
            ekdys_server::authorization::state::validate_archive_location(
                archive,
                Path::new(path),
                Path::new(configuration),
                Path::new(checkpoint),
            )?;
        }
        if let OfflineOperation::TransferArchive {
            source,
            destination,
            ..
        } = operation
        {
            ekdys_server::authorization::state::validate_archive_transfer_location(
                source,
                destination,
                Path::new(path),
                Path::new(configuration),
                Path::new(checkpoint),
            )?;
        }
        let key = read_authorization_key(!matches!(
            operation,
            OfflineOperation::Recover { .. } | OfflineOperation::CommitRotation { .. }
        ))?;
        // Authenticate a sealed administrator policy as well as the state.
        let _configuration = bootstrap.unlock_authorization(&key)?;
        if let OfflineOperation::Recover { old, new } = operation {
            return recover_state(Path::new(path), old, new, &key, &binding);
        }
        if let OfflineOperation::CommitRotation {
            old,
            new,
            path: archive,
        } = operation
        {
            let mut input = [0; CIPHERTEXT_CHARS + 1];
            let size = read_pipe_input(&mut input)?;
            let ciphertext =
                std::str::from_utf8(&input[..size]).map_err(|_| "invalid_authorization_state")?;
            let store = AuthorizationStateStore::commit_rotation(
                Path::new(path),
                old,
                new,
                ciphertext,
                &key,
                &binding,
                archive,
            )?;
            write_stdout(format_args!(
                "authorization_state_rotated {} {new}\n",
                store.state().revision(),
            ))
            .map_err(|_| "authorization_state_unknown")
        } else if let OfflineOperation::TransferArchive {
            hash,
            archive_hash,
            source,
            destination,
        } = operation
        {
            let mut store = AuthorizationStateStore::load(Path::new(path), hash, &key, &binding)?;
            let receipt = store.transfer_archive(&key, archive_hash, source, destination)?;
            write_stdout(format_args!(
                "authorization_archive_transferred {} {} {}\n",
                receipt.revision(),
                receipt.count(),
                receipt.hash(),
            ))
            .map_err(|_| "authorization_archive_unknown")
        } else if let OfflineOperation::PrepareRotation {
            hash,
            path: archive,
        } = operation
        {
            let mut store = AuthorizationStateStore::load(Path::new(path), hash, &key, &binding)?;
            let candidate = store.prepare_rotation(&key, archive)?;
            write_stdout(format_args!(
                "authorization_state_prepared {} {} {} {}\n",
                store.expected_hash(),
                candidate.hash(),
                candidate.revision(),
                candidate.ciphertext(),
            ))
        } else if let OfflineOperation::Archive {
            hash,
            path: archive,
        } = operation
        {
            let mut store = AuthorizationStateStore::load(Path::new(path), hash, &key, &binding)?;
            let receipt = store.archive(&key, archive)?;
            write_stdout(format_args!(
                "authorization_state_archived {} {} {}\n",
                receipt.revision(),
                receipt.count(),
                receipt.hash(),
            ))
            .map_err(|_| "authorization_archive_unknown")
        } else {
            let hash = AuthorizationStateStore::initialize(Path::new(path), &key, &binding)?;
            write_stdout(format_args!("authorization_state_initialized {hash}\n"))
                .map_err(|_| "authorization_state_unknown")
        }
    })())
}

fn recover_protected_state(
    arguments: &[OsString],
    provider: Option<StartupProviderTrust>,
) -> Result<(), &'static str> {
    let [
        _,
        _,
        credentials,
        hash,
        deployment,
        state,
        configuration,
        checkpoint,
        old,
    ] = arguments
    else {
        return Err(USAGE);
    };
    let old = state_hash(old)?;
    let source = ProtectedInput::parse(
        Path::new(credentials),
        hash,
        deployment,
        ekdys_server::bootstrap::provider::StartupKeyPurpose::StateRecovery,
        provider,
    )?;
    let state = Path::new(state);
    let configuration = Path::new(configuration);
    let checkpoint = Path::new(checkpoint);
    // This is an explicit state-only operation. A stored database selection is
    // neither opened nor interpreted as a grant; its protected root stays inside
    // the snapshot. The wrap frame leaves the original candidate input unread.
    let credentials = source.load(configuration, checkpoint, state, false, false)?;
    let (trust, state_id, new, key, _storage) = credentials.into_parts();
    let bootstrap = load_configuration(configuration, checkpoint, &trust)?;
    if bootstrap.authorization_state_id() != Some(state_id) {
        return Err("startup_credentials_state_mismatch");
    }
    let binding = bootstrap
        .authorization_state_binding()
        .ok_or("unexpected_authorization_state")?;
    let _configuration = bootstrap.unlock_authorization(&key)?;
    recover_state(state, old, &new, &key, &binding)
}

/// Both explicit key sources enter the original bounded candidate and state
/// transition. Keep its lease through the success receipt and report unknown
/// output without compensating or retrying a possibly committed recovery.
fn recover_state(
    state: &Path,
    old: &str,
    new: &str,
    key: &AuthorizationKey,
    binding: &[u8; 32],
) -> Result<(), &'static str> {
    let mut input = [0; CIPHERTEXT_CHARS + 1];
    let size = read_pipe_input(&mut input)?;
    let ciphertext =
        std::str::from_utf8(&input[..size]).map_err(|_| "invalid_authorization_state")?;
    let _store = AuthorizationStateStore::recover(state, old, new, ciphertext, key, binding)?;
    write_stdout(format_args!("authorization_state_recovered {new}\n"))
        .map_err(|_| "authorization_state_unknown")
}

#[cfg(test)]
mod tests;
