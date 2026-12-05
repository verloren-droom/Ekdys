//! Release one explicitly selected obsolete local snapshot only after a valid
//! equivalent recovery copy is independently selected and synchronized.

use super::*;
use crate::{
    authorization::state::AuthorizationStateStore, bootstrap::publication::load_configuration,
};

struct Selection<'a> {
    path: &'a Path,
    hash: [u8; 32],
}

impl<'a> Selection<'a> {
    fn new((path, hash): (&'a Path, &str)) -> Result<Self, &'static str> {
        Ok(Self {
            path,
            hash: parse_hex(hash).ok_or("invalid_startup_credentials_hash")?,
        })
    }
}

/// A normal snapshot and two independently selected local files. The new
/// Recovery must authenticate the same complete payload as the normal source.
/// Without its lost root the obsolete file cannot be AEAD-authenticated or
/// identified as Recovery: the trusted caller explicitly authorizes release of
/// the exact ciphertext selected by its old pin. This is neither secure erasure
/// nor revocation of any root, exported key, other copy or already-loaded owner.
pub struct StartupSnapshotRetirement<'a> {
    source: Selection<'a>,
    replacement: Selection<'a>,
    obsolete: Selection<'a>,
    deployment_id: String,
}

impl<'a> StartupSnapshotRetirement<'a> {
    /// Parse every independent reference before requesting either key or doing
    /// file I/O. The obsolete pin must differ from both retained selections.
    pub fn new(
        source: (&'a Path, &str),
        replacement: (&'a Path, &str),
        obsolete: (&'a Path, &str),
        deployment: &str,
    ) -> Result<Self, &'static str> {
        let source = Selection::new(source)?;
        let replacement = Selection::new(replacement)?;
        let obsolete = Selection::new(obsolete)?;
        deployment_binding(deployment)?;
        if obsolete.hash == source.hash || obsolete.hash == replacement.hash {
            return Err("startup_credentials_invalid_target");
        }
        Ok(Self {
            source,
            replacement,
            obsolete,
            deployment_id: deployment.to_owned(),
        })
    }

    /// Require three actual private snapshot directories, separate from the
    /// original configuration, checkpoint and state owners, before key supply.
    pub fn validate_location(
        &self,
        state: &Path,
        configuration: &Path,
        checkpoint: &Path,
    ) -> Result<(), &'static str> {
        for selection in [&self.source, &self.replacement, &self.obsolete] {
            validate_location(selection.path, configuration, checkpoint, state)?;
        }
        let source = Target::open(self.source.path, Role::StartupCredentials)?;
        let replacement = Target::open(self.replacement.path, Role::StartupCredentials)?;
        let obsolete = Target::open(self.obsolete.path, Role::StartupCredentials)?;
        source.require_separate_directory(&replacement.directory)?;
        source.require_separate_directory(&obsolete.directory)?;
        replacement.require_separate_directory(&obsolete.directory)?;
        crate::authorization::state::validate_location(state, configuration, checkpoint)
    }

    /// Confirm a current, usable normal source and its equivalent existing
    /// Recovery before releasing the selected obsolete name. The replacement
    /// and its pin/root must already be retained independently. Neither normal
    /// current nor replacement is rewritten; missing obsolete names still need
    /// full current/replacement authentication and directory synchronization.
    /// Unknown results require explicit identical-input confirmation, without
    /// automatic retry, rollback, replacement generation or old-file recovery.
    pub fn retire(
        &self,
        state: &Path,
        configuration: &Path,
        checkpoint: &Path,
        wrapping_key: &AuthorizationKey,
        new_root: Zeroizing<[u8; 32]>,
    ) -> Result<(), &'static str> {
        validate_wrapping_key(wrapping_key)?;
        if bool::from(new_root.as_ref().ct_eq(&[0; 32])) {
            return Err("startup_credentials_key_invalid");
        }
        if wrapping_key.matches_key(&new_root) {
            return Err("startup_credentials_key_reuse");
        }
        self.validate_location(state, configuration, checkpoint)?;
        let source_hash = encode_hex(&self.source.hash);
        let credentials = StartupCredentials::load(
            self.source.path,
            &source_hash,
            &self.deployment_id,
            wrapping_key,
        )?;
        let (trust, state_id, state_hash, authorization_key, _storage) = credentials.into_parts();
        let bootstrap = load_configuration(configuration, checkpoint, &trust)?;
        if bootstrap.authorization_state_id() != Some(state_id) {
            return Err("startup_credentials_state_mismatch");
        }
        let state_binding = bootstrap
            .authorization_state_binding()
            .ok_or("authorization_state_required")?;
        let _bootstrap = bootstrap.unlock_authorization(&authorization_key)?;
        let mut state_owner =
            AuthorizationStateStore::load(state, &state_hash, &authorization_key, &state_binding)?;

        let source = Target::open(self.source.path, Role::StartupCredentials)?;
        let replacement = Target::open(self.replacement.path, Role::StartupCredentials)?;
        let obsolete = Target::open(self.obsolete.path, Role::StartupCredentials)?;
        source.require_separate_directory(&replacement.directory)?;
        source.require_separate_directory(&obsolete.directory)?;
        replacement.require_separate_directory(&obsolete.directory)?;
        for target in [&source, &replacement, &obsolete] {
            for owner in [state, configuration, checkpoint] {
                target.require_separate_from(owner)?;
            }
        }
        // Fixed nonblocking order after the original state lifetime lease.
        source.lock()?;
        replacement.lock()?;
        obsolete.lock()?;
        let binding = deployment_binding(&self.deployment_id)?;
        let selected = read(
            &source,
            &self.source.hash,
            wrapping_key,
            &binding,
            Purpose::Startup,
        )?;
        let (replacement_file, replacement_ciphertext) =
            read_ciphertext(&replacement, &self.replacement.hash)?;
        let replacement_key = AuthorizationKey::new(new_root);
        let retained = open(
            &replacement_ciphertext,
            &replacement_key,
            &binding,
            Purpose::Recovery,
        )?;
        if !bool::from(selected.as_ref().ct_eq(retained.as_ref())) {
            return Err("startup_credentials_transition_invalid");
        }
        replacement
            .synchronize(&replacement_file)
            .map_err(|_| "startup_credentials_unknown")?;
        state_owner.verify_current(&authorization_key)?;
        if obsolete.exists()? {
            let (file, ciphertext) = read_ciphertext(&obsolete, &self.obsolete.hash)?;
            // Only the independently selected byte identity and strict envelope
            // spelling are available when the old recovery root has been lost.
            if parse_hex::<ENVELOPE_BYTES>(&ciphertext).is_none() {
                return Err("invalid_startup_credentials");
            }
            obsolete.remove_verified(&file)
        } else {
            obsolete
                .directory
                .sync_all()
                .map_err(|_| "startup_credentials_unknown")
        }
    }
}

#[cfg(test)]
mod tests;
