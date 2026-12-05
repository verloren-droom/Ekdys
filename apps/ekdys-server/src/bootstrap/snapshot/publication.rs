//! Publish an independently selected storage snapshot to one stable startup
//! path. The trusted deployment supplies its real state directory mapping;
//! neither this local copy nor its locks establish global current authority.

use super::*;
use crate::{
    authorization::state::AuthorizationStateStore, bootstrap::publication::load_configuration,
};

/// Two external expectations under the same deployment and wrapping key.
/// Storage and configuration/state expectations may change while the signing
/// root, state ID and authorization key remain fixed.
pub struct StartupStoragePublication {
    previous: [u8; 32],
    proposed: [u8; 32],
    deployment_id: String,
}

impl StartupStoragePublication {
    /// Validate all public references before the controller requests its key.
    pub fn new(old_hash: &str, new_hash: &str, deployment_id: &str) -> Result<Self, &'static str> {
        let previous = parse_hex(old_hash).ok_or("invalid_startup_credentials_hash")?;
        let proposed = parse_hex(new_hash).ok_or("invalid_startup_credentials_hash")?;
        deployment_binding(deployment_id)?;
        Ok(Self {
            previous,
            proposed,
            deployment_id: deployment_id.to_owned(),
        })
    }

    /// Check snapshot/state separation before requesting a key. Configuration
    /// and checkpoint separation remains with their original loading owner.
    /// Publication repeats these checks before authenticating either snapshot.
    pub fn validate_location(
        current: &Path,
        candidate: &Path,
        state: &Path,
        configuration: &Path,
        checkpoint: &Path,
    ) -> Result<(), &'static str> {
        for credentials in [current, candidate] {
            validate_location(credentials, configuration, checkpoint, state)?;
        }
        let current = Target::open(current, Role::StartupCredentials)?;
        current.require_separate_from(candidate)?;
        crate::authorization::state::validate_location(state, configuration, checkpoint)
    }

    /// Authenticate the proposed configuration and state before publishing its
    /// exact ciphertext. Cooperating services using the same state directory
    /// must stop first. Copy/handoff and independent pin custody remain external.
    pub fn publish(
        &self,
        current: &Path,
        candidate: &Path,
        state: &Path,
        configuration: &Path,
        checkpoint: &Path,
        wrapping_key: &AuthorizationKey,
    ) -> Result<String, &'static str> {
        validate_wrapping_key(wrapping_key)?;
        Self::validate_location(current, candidate, state, configuration, checkpoint)?;

        // Candidate authentication borrows its own short lease. The selected
        // state owner is then retained before either publication lease is taken.
        let proposed_hash = encode_hex(&self.proposed);
        let credentials =
            StartupCredentials::load(candidate, &proposed_hash, &self.deployment_id, wrapping_key)?;
        let (trust, state_id, state_hash, authorization_key, Some(_)) = credentials.into_parts()
        else {
            return Err("startup_credentials_storage_required");
        };
        let bootstrap = load_configuration(configuration, checkpoint, &trust)?;
        if bootstrap.authorization_state_id() != Some(state_id) {
            return Err("startup_credentials_state_mismatch");
        }
        let state_binding = bootstrap
            .authorization_state_binding()
            .ok_or("authorization_state_required")?;
        // Public policy remains a supported mode; sealed policy additionally
        // authenticates this same key before the state is admitted.
        let _bootstrap = bootstrap.unlock_authorization(&authorization_key)?;
        let mut state_owner =
            AuthorizationStateStore::load(state, &state_hash, &authorization_key, &state_binding)?;

        let current_target = Target::open(current, Role::StartupCredentials)?;
        let candidate_target = Target::open(candidate, Role::StartupCredentials)?;
        current_target.require_separate_directory(&candidate_target.directory)?;
        // All locks are nonblocking. No runtime owner is retried or stopped here.
        current_target.lock()?;
        candidate_target.lock()?;
        let binding = deployment_binding(&self.deployment_id)?;
        let (candidate_file, candidate_ciphertext) =
            read_ciphertext(&candidate_target, &self.proposed)?;
        let proposed = open(
            &candidate_ciphertext,
            wrapping_key,
            &binding,
            Purpose::Startup,
        )?;
        let (current_file, current_ciphertext) = current_target.read()?;
        let installed_hash = credentials_hash(&current_ciphertext);
        if installed_hash != self.previous && installed_hash != self.proposed {
            return Err("startup_credentials_mismatch");
        }
        let installed = open(
            &current_ciphertext,
            wrapping_key,
            &binding,
            Purpose::Startup,
        )?;
        if installed[STORAGE_TAG] != 1 || proposed[STORAGE_TAG] != 1 {
            return Err("startup_credentials_storage_required");
        }
        // CURRENT can predate committed configuration/state updates. Only the
        // independently selected candidate must match their present files;
        // publication preserves these three startup bindings across that move.
        let same_binding = installed[ROOT].ct_eq(&proposed[ROOT])
            & installed[STATE_ID].ct_eq(&proposed[STATE_ID])
            & installed[AUTHORIZATION_KEY].ct_eq(&proposed[AUTHORIZATION_KEY]);
        if !bool::from(same_binding) {
            return Err("startup_credentials_transition_invalid");
        }

        // This is one selected-file replacement, not a configuration/state
        // transaction. Their authentication above makes no cross-owner promise.
        candidate_target
            .synchronize(&candidate_file)
            .map_err(|_| "startup_credentials_unknown")?;
        state_owner.verify_current(&authorization_key)?;
        if installed_hash == self.proposed {
            current_target
                .synchronize(&current_file)
                .map_err(|_| "startup_credentials_unknown")?;
        } else {
            // Preserve the exact independently selected bytes. Do not reseal,
            // roll back an attempted installation, or learn another expectation.
            current_target.replace(candidate_ciphertext.as_bytes())?;
        }
        Ok(proposed_hash)
    }
}
