//! Publish validated signed changes with a separately held, fail-closed checkpoint.
//!
//! The two directory locks coordinate cooperating local owners. Ancestor paths,
//! ACLs and owners bypassing this protocol remain outside that coordination.

mod checkpoint;

use crate::{
    authorization::policy::AuthorizationKey,
    bootstrap::credentials::{BootstrapConfiguration, BootstrapTrust},
    private_file::{Role, Target},
};
pub(crate) use checkpoint::ChangeKind;
use checkpoint::Checkpoint;
use std::{os::unix::fs::MetadataExt, path::Path};

/// Drop configuration first, then checkpoint: the reverse of acquisition.
struct LockedFiles {
    pub configuration: Target,
    pub checkpoint: Target,
}

impl LockedFiles {
    pub fn open(configuration: &Path, checkpoint: &Path) -> Result<Self, &'static str> {
        let checkpoint = Target::open(checkpoint, Role::Checkpoint)?;
        checkpoint.lock()?;
        let configuration = Target::open(configuration, Role::Configuration)?;
        let checkpoint_metadata = checkpoint
            .directory
            .metadata()
            .map_err(|_| "credential_checkpoint_unavailable")?;
        let configuration_metadata = configuration
            .directory
            .metadata()
            .map_err(|_| "credential_publication_unavailable")?;
        if checkpoint_metadata.dev() == configuration_metadata.dev()
            && checkpoint_metadata.ino() == configuration_metadata.ino()
        {
            return Err("credential_checkpoint_invalid_target");
        }
        configuration.lock()?;
        Ok(Self {
            configuration,
            checkpoint,
        })
    }
}

/// Load startup or online policy only from a matching ready checkpoint.
/// Both directory locks remain owned until the verified snapshot is complete.
pub fn load_configuration(
    configuration: &Path,
    checkpoint: &Path,
    trust: &BootstrapTrust,
) -> Result<BootstrapConfiguration, &'static str> {
    let files = LockedFiles::open(configuration, checkpoint)?;
    let (_, checkpoint) = Checkpoint::read(&files.checkpoint)?;
    checkpoint.require_ready(trust)?;
    let (_, raw) = files.configuration.read_for_loading()?;
    BootstrapConfiguration::from_json(&raw, trust)
}

/// Establish a ready checkpoint for an existing, independently pinned file.
/// An existing checkpoint is never replaced, including an unresolved pending one.
pub fn initialize_checkpoint(
    configuration: &Path,
    checkpoint: &Path,
    trust: &BootstrapTrust,
) -> Result<(), &'static str> {
    let files = LockedFiles::open(configuration, checkpoint)?;
    let (file, raw) = files.configuration.read()?;
    BootstrapConfiguration::from_json(&raw, trust)?;
    files
        .configuration
        .synchronize(&file)
        .map_err(|_| "credential_publication_failed")?;
    if files.checkpoint.exists()? {
        return Err("credential_checkpoint_exists");
    }
    files.checkpoint.create(&Checkpoint::ready(trust).bytes())
}

/// Two independently supplied expectations using the same external signing root.
/// Construction validates the proposed digest before any target file I/O.
pub struct CredentialPublication<'a> {
    current: &'a BootstrapTrust,
    proposed: BootstrapTrust,
}

/// The verified ready file observed under both directory locks and synchronized.
/// A match does not identify a particular rename or authorize a policy change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialMatch {
    /// Only the independently retained previous digest matches.
    Previous,
    /// Only the independently retained proposed digest matches.
    Proposed,
    /// Both supplied digests are equal and match the file.
    Same,
}

impl<'a> CredentialPublication<'a> {
    pub fn new(current: &'a BootstrapTrust, expected_new_hash: &str) -> Result<Self, &'static str> {
        Ok(Self {
            current,
            proposed: current.for_configuration(expected_new_hash)?,
        })
    }

    pub(crate) fn require_changed_configuration(&self) -> Result<(), &'static str> {
        if self.current.configuration_hash() == self.proposed.configuration_hash() {
            Err("authorization_replacement_unchanged")
        } else {
            Ok(())
        }
    }

    /// Commit pending before touching policy, then policy before ready new.
    /// No failure after a possible pending commit restores ready old or retries.
    pub fn publish(
        &self,
        configuration: &Path,
        checkpoint: &Path,
        raw: &str,
    ) -> Result<(), &'static str> {
        self.publish_restriction(configuration, checkpoint, raw, None)
    }

    /// Validate confidential authorization before starting the same publication
    /// transaction. The borrowed key never becomes part of a checkpoint.
    pub fn publish_with_authorization_key(
        &self,
        configuration: &Path,
        checkpoint: &Path,
        raw: &str,
        key: &AuthorizationKey,
    ) -> Result<(), &'static str> {
        self.publish_restriction(configuration, checkpoint, raw, Some(key))
    }

    fn publish_restriction(
        &self,
        configuration: &Path,
        checkpoint: &Path,
        raw: &str,
        key: Option<&AuthorizationKey>,
    ) -> Result<(), &'static str> {
        self.publish_change(
            configuration,
            checkpoint,
            raw,
            ChangeKind::Restriction,
            |previous, proposed| prepare_restriction(previous, proposed, key),
        )
    }

    // A guard returned by the owning validator stays alive through every write.
    // Package replacement uses it to retain the authorization-state lease.
    pub(crate) fn publish_change<T>(
        &self,
        configuration: &Path,
        checkpoint: &Path,
        raw: &str,
        kind: ChangeKind,
        prepare: impl FnOnce(
            Option<BootstrapConfiguration>,
            BootstrapConfiguration,
        ) -> Result<T, &'static str>,
    ) -> Result<(), &'static str> {
        let files = LockedFiles::open(configuration, checkpoint)?;
        let (_, state) = Checkpoint::read(&files.checkpoint)?;
        state.require_ready(self.current)?;
        let (_, original) = files.configuration.read()?;
        let previous = BootstrapConfiguration::from_json(&original, self.current)?;
        let proposed = BootstrapConfiguration::from_json(raw, &self.proposed)?;
        let _guard = prepare(Some(previous), proposed)?;
        files
            .checkpoint
            .replace(&Checkpoint::pending_change(kind, self.current, &self.proposed).bytes())?;
        files
            .configuration
            .replace(raw.as_bytes())
            .map_err(transaction_error)?;
        files
            .checkpoint
            .replace(&Checkpoint::ready(&self.proposed).bytes())
            .map_err(transaction_error)
    }

    /// Explicitly finish a retained pending transaction in the forward direction.
    /// Ready new also permits confirmation after a lost success response.
    pub fn recover(
        &self,
        configuration: &Path,
        checkpoint: &Path,
        raw: &str,
    ) -> Result<(), &'static str> {
        self.recover_restriction(configuration, checkpoint, raw, None)
    }

    /// Recovery authenticates the confidential candidate even when it was
    /// already installed before the previous result became unknown.
    pub fn recover_with_authorization_key(
        &self,
        configuration: &Path,
        checkpoint: &Path,
        raw: &str,
        key: &AuthorizationKey,
    ) -> Result<(), &'static str> {
        self.recover_restriction(configuration, checkpoint, raw, Some(key))
    }

    fn recover_restriction(
        &self,
        configuration: &Path,
        checkpoint: &Path,
        raw: &str,
        key: Option<&AuthorizationKey>,
    ) -> Result<(), &'static str> {
        self.recover_change(
            configuration,
            checkpoint,
            raw,
            ChangeKind::Restriction,
            key,
            |previous, proposed| prepare_restriction(previous, proposed, key),
        )
    }

    pub(crate) fn recover_change<T>(
        &self,
        configuration: &Path,
        checkpoint: &Path,
        raw: &str,
        kind: ChangeKind,
        key: Option<&AuthorizationKey>,
        prepare: impl FnOnce(
            Option<BootstrapConfiguration>,
            BootstrapConfiguration,
        ) -> Result<T, &'static str>,
    ) -> Result<(), &'static str> {
        let files = LockedFiles::open(configuration, checkpoint)?;
        let (checkpoint_file, state) = Checkpoint::read(&files.checkpoint)?;
        match state {
            Checkpoint::Pending { .. } | Checkpoint::PackagesPending { .. } => {
                state.require_pending(kind, self.current, &self.proposed)?;
                let proposed = BootstrapConfiguration::from_json(raw, &self.proposed)?;
                verify_for_recovery(&proposed, key)?;
                let (file, original) = files.configuration.read()?;
                let (previous, matches) = BootstrapConfiguration::from_expectations(
                    &original,
                    self.current,
                    &self.proposed,
                )?;
                let needs_installation = matches.0 && !matches.1;
                let _guard = prepare(needs_installation.then_some(previous), proposed)?;
                // A prior unknown result may have left a visible but unsynced
                // pending file. Confirm its durability before touching policy.
                files
                    .checkpoint
                    .synchronize(&checkpoint_file)
                    .map_err(|_| "credential_publication_unknown")?;
                if needs_installation {
                    files
                        .configuration
                        .replace(raw.as_bytes())
                        .map_err(transaction_error)?;
                } else {
                    files
                        .configuration
                        .synchronize(&file)
                        .map_err(|_| "credential_publication_unknown")?;
                }
                files
                    .checkpoint
                    .replace(&Checkpoint::ready(&self.proposed).bytes())
                    .map_err(transaction_error)
            }
            Checkpoint::Ready { .. } => {
                state.require_ready(&self.proposed)?;
                let proposed = BootstrapConfiguration::from_json(raw, &self.proposed)?;
                verify_for_recovery(&proposed, key)?;
                let (file, original) = files.configuration.read()?;
                BootstrapConfiguration::from_json(&original, &self.proposed)?;
                let _guard = prepare(None, proposed)?;
                files
                    .configuration
                    .synchronize(&file)
                    .and_then(|()| files.checkpoint.synchronize(&checkpoint_file))
                    .map_err(|_| "credential_publication_unknown")
            }
        }
    }

    /// Observe only a ready checkpoint and its matching signed file.
    /// Pending state requires explicit forward recovery; no target is modified.
    pub fn reconcile(
        &self,
        configuration: &Path,
        checkpoint: &Path,
    ) -> Result<CredentialMatch, &'static str> {
        let files = LockedFiles::open(configuration, checkpoint)?;
        let (checkpoint_file, state) = Checkpoint::read(&files.checkpoint)?;
        if state.is_pending() {
            return Err("credential_checkpoint_pending");
        }
        let (observed, trust) = if state == Checkpoint::ready(self.current) {
            if self.current.configuration_hash() == self.proposed.configuration_hash() {
                (CredentialMatch::Same, self.current)
            } else {
                (CredentialMatch::Previous, self.current)
            }
        } else {
            state.require_ready(&self.proposed)?;
            (CredentialMatch::Proposed, &self.proposed)
        };
        let (file, raw) = files.configuration.read()?;
        BootstrapConfiguration::from_json(&raw, trust)?;
        files
            .configuration
            .synchronize(&file)
            .and_then(|()| files.checkpoint.synchronize(&checkpoint_file))
            .map_err(|_| "credential_reconciliation_unknown")?;
        Ok(observed)
    }
}

fn prepare_restriction(
    previous: Option<BootstrapConfiguration>,
    proposed: BootstrapConfiguration,
    key: Option<&AuthorizationKey>,
) -> Result<(), &'static str> {
    match previous {
        Some(previous) => validate_restriction(previous, proposed, key),
        None => Ok(()), // Recovery already authenticated the installed candidate.
    }
}

fn validate_restriction(
    previous: BootstrapConfiguration,
    proposed: BootstrapConfiguration,
    key: Option<&AuthorizationKey>,
) -> Result<(), &'static str> {
    if let Some(key) = key {
        proposed.require_restriction_with_key(&previous, key)?;
    } else {
        proposed.require_restriction_of(&previous)?;
    }
    let (mut credentials, administrator, _) = previous.into_parts();
    let update = proposed.into_credential_update(&administrator)?;
    credentials.apply_restrictions(update)?;
    Ok(())
}

fn verify_for_recovery(
    configuration: &BootstrapConfiguration,
    key: Option<&AuthorizationKey>,
) -> Result<(), &'static str> {
    if configuration.requires_authorization_key() {
        configuration.verify_authorization_key(key.ok_or("authorization_key_required")?)?;
    }
    Ok(())
}

fn transaction_error(error: &'static str) -> &'static str {
    match error {
        "credential_publication_cleanup_failed"
        | "credential_publication_unknown_cleanup_failed" => {
            "credential_publication_unknown_cleanup_failed"
        }
        _ => "credential_publication_unknown",
    }
}

#[cfg(test)]
mod tests;
