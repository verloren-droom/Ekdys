//! Encrypted authorization decisions with an independently retained current hash.
//!
//! The controller must retain a prospective candidate and its hash before
//! acknowledging commit. A local file is not a global freshness authority.

use crate::{
    authorization::sealed::AuthorizationKey,
    encoding::{encode_hex, parse_hex},
    private_file::{Role, Target},
};
use ekdys_core::Capability;
use ekdys_package::Package;
use ring::digest::{Context, SHA256, digest};
use std::path::Path;

mod archive_transfer;
mod codec;
mod history;

pub use archive_transfer::validate_archive_transfer_location;
pub use codec::CIPHERTEXT_CHARS;
use codec::{open, seal};
pub use history::{HistoryReceipt, MAX_HISTORY_ARCHIVES, validate_history_locations};

const MAX_DECISIONS: usize = 16;
/// A full segment must be archived and explicitly rotated before another choice.
pub const MAX_HISTORY_ENTRIES: usize = 256;

/// Validate the state directory before requesting a key or creating any file.
/// Its lifetime lease must not block credential or checkpoint transactions.
pub fn validate_location(
    path: &Path,
    configuration: &Path,
    checkpoint: &Path,
) -> Result<(), &'static str> {
    let target = Target::open(path, Role::AuthorizationState)?;
    target.require_separate_from(configuration)?;
    target.require_separate_from(checkpoint)
}

/// Check archive destinations before requesting the external key. The active
/// state owner also compares the original held directory when archiving.
pub fn validate_archive_location(
    archive: &Path,
    state: &Path,
    configuration: &Path,
    checkpoint: &Path,
) -> Result<(), &'static str> {
    let target = Target::open(archive, Role::AuthorizationArchive)?;
    for other in [state, configuration, checkpoint] {
        target.require_separate_from(other)?;
    }
    Ok(())
}

/// One declared permission of exact admitted package bytes. The package digest
/// includes its manifest, scope, purpose, required flag and JavaScript source.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PermissionKey([u8; 32]);

impl PermissionKey {
    pub fn for_package(package: &Package, capability: Capability) -> Result<Self, &'static str> {
        if !package
            .manifest()
            .permissions
            .iter()
            .any(|permission| permission.capability == capability)
        {
            return Err("authorization_permission_undeclared");
        }
        let mut context = Context::new(&SHA256);
        context.update(b"Ekdys persistent permission decision\0");
        context.update(package.sha256());
        context.update(capability.as_str().as_bytes());
        let mut bytes = [0; 32];
        bytes.copy_from_slice(context.finish().as_ref());
        Ok(Self(bytes))
    }
}

/// One committed configuration-administrator choice. Its sequence number is
/// its segment offset plus the base revision plus one. It does not assert a
/// Host effect or wall time.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AuthorizationDecision {
    Locked,
    Unlocked,
    Permission { key: PermissionKey, allowed: bool },
}

/// Authenticated ordered choices, never grants, tickets or business-subject ACLs.
/// The current segment extends the authenticated baseline of the previous full
/// segment. Loading current decisions never requires replaying archive files.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthorizationState {
    previous_hash: [u8; 32],
    base_revision: u64,
    previous_segment_hash: [u8; 32],
    baseline_locked: bool,
    baseline_decisions: Vec<(PermissionKey, bool)>,
    history: Vec<AuthorizationDecision>,
}

impl AuthorizationState {
    pub fn locked(&self) -> bool {
        self.history
            .iter()
            .rev()
            .find_map(|decision| match decision {
                AuthorizationDecision::Locked => Some(true),
                AuthorizationDecision::Unlocked => Some(false),
                AuthorizationDecision::Permission { .. } => None,
            })
            .unwrap_or(self.baseline_locked)
    }

    pub fn revision(&self) -> u64 {
        self.base_revision
            .checked_add(self.history.len() as u64)
            .expect("authenticated state revisions cannot overflow")
    }

    pub fn base_revision(&self) -> u64 {
        self.base_revision
    }

    pub fn previous_segment_hash(&self) -> String {
        encode_hex(&self.previous_segment_hash)
    }

    pub fn decision(&self, target: PermissionKey) -> Option<bool> {
        self.history
            .iter()
            .rev()
            .find_map(|decision| match decision {
                AuthorizationDecision::Permission { key, allowed } if *key == target => {
                    Some(*allowed)
                }
                _ => None,
            })
            .or_else(|| {
                self.baseline_decisions
                    .iter()
                    .find_map(|(key, allowed)| (*key == target).then_some(*allowed))
            })
    }

    pub fn history(&self) -> &[AuthorizationDecision] {
        &self.history
    }

    fn effective_decisions(&self) -> Result<Vec<(PermissionKey, bool)>, &'static str> {
        permission_dictionary(self)?
            .into_iter()
            .map(|key| {
                self.decision(key)
                    .map(|allowed| (key, allowed))
                    .ok_or("invalid_authorization_state")
            })
            .collect()
    }
}

/// An encrypted proposal. Exposing it conveys no authority to commit or unlock.
pub struct StateCandidate {
    ciphertext: String,
    hash: String,
    state: AuthorizationState,
}

impl StateCandidate {
    pub fn ciphertext(&self) -> &str {
        &self.ciphertext
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }

    pub fn revision(&self) -> u64 {
        self.state.revision()
    }

    pub fn locked(&self) -> bool {
        self.state.locked()
    }
}

/// The control owner holds the expected digest and decoded snapshot. A single
/// directory lease excludes another cooperating live owner or offline writer
/// until Drop. Keys remain borrowed; no background task is created.
pub struct AuthorizationStateStore {
    target: Target,
    binding: [u8; 32],
    hash: [u8; 32],
    state: AuthorizationState,
    retired: bool,
}

/// Metadata confirming an exact encrypted copy, never a new current authority.
pub struct ArchiveReceipt {
    revision: u64,
    count: usize,
    hash: String,
}

impl ArchiveReceipt {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }
}

impl AuthorizationStateStore {
    /// Initialize locked. A retained initial locked snapshot can be authenticated
    /// and confirmed after a lost setup response. Successors are never adopted
    /// here, and existing targets are never overwritten or reset.
    pub fn initialize(
        path: &Path,
        key: &AuthorizationKey,
        binding: &[u8; 32],
    ) -> Result<String, &'static str> {
        let target = Target::open(path, Role::AuthorizationState)?;
        target.lock()?;
        if target.exists()? {
            let (file, ciphertext) = target.read()?;
            let observed = hash(&ciphertext);
            let state = open(&ciphertext, &observed, key, binding)?;
            if state.base_revision != 1 || !state.history.is_empty() {
                return Err("authorization_state_exists");
            }
            target
                .synchronize(&file)
                .map_err(|_| "authorization_state_unknown")?;
            return Ok(encode_hex(&observed));
        }
        let candidate = seal(
            AuthorizationState {
                previous_hash: [0; 32],
                base_revision: 1,
                previous_segment_hash: [0; 32],
                baseline_locked: true,
                baseline_decisions: Vec::new(),
                history: Vec::new(),
            },
            key,
            binding,
        )?;
        target.create(candidate.ciphertext.as_bytes())?;
        Ok(candidate.hash)
    }

    pub fn load(
        path: &Path,
        expected_hash: &str,
        key: &AuthorizationKey,
        binding: &[u8; 32],
    ) -> Result<Self, &'static str> {
        let hash = decode_hash(expected_hash)?;
        let target = Target::open(path, Role::AuthorizationState)?;
        target.lock()?;
        let (_, ciphertext) = target.read()?;
        let state = open(&ciphertext, &hash, key, binding)?;
        Ok(Self {
            target,
            binding: *binding,
            hash,
            state,
            retired: false,
        })
    }

    pub fn state(&self) -> &AuthorizationState {
        &self.state
    }

    pub fn expected_hash(&self) -> String {
        encode_hex(&self.hash)
    }

    /// Prepare in memory only. Repeated same-value decisions append a new event,
    /// so a retained old receipt cannot acknowledge a later administrator choice.
    pub fn prepare(
        &self,
        locked: bool,
        key: &AuthorizationKey,
    ) -> Result<StateCandidate, &'static str> {
        self.prepare_decision(
            if locked {
                AuthorizationDecision::Locked
            } else {
                AuthorizationDecision::Unlocked
            },
            key,
        )
    }

    /// Record a new explicit choice. It does not grant access or change the
    /// whole-Host lock; the caller separately owns fresh consent and Host state.
    pub fn prepare_permission(
        &self,
        permission: PermissionKey,
        allowed: bool,
        key: &AuthorizationKey,
    ) -> Result<StateCandidate, &'static str> {
        self.prepare_decision(
            AuthorizationDecision::Permission {
                key: permission,
                allowed,
            },
            key,
        )
    }

    fn prepare_decision(
        &self,
        decision: AuthorizationDecision,
        key: &AuthorizationKey,
    ) -> Result<StateCandidate, &'static str> {
        self.require_active()?;
        if self.state.history.len() == MAX_HISTORY_ENTRIES {
            return Err("authorization_history_capacity");
        }
        self.state
            .revision()
            .checked_add(1)
            .ok_or("authorization_revision_capacity")?;
        let mut proposed = self.state.clone();
        proposed.previous_hash = self.hash;
        proposed.history.push(decision);
        seal(proposed, key, &self.binding)
    }

    /// Reauthenticate the current file through the held directory descriptor.
    /// A failure retires this owner; observing a count is never permission to
    /// silently adopt another snapshot or continue with stale in-memory history.
    pub fn verify_current(&mut self, key: &AuthorizationKey) -> Result<(), &'static str> {
        self.verified_ciphertext(key).map(|_| ())
    }

    fn verified_ciphertext(&mut self, key: &AuthorizationKey) -> Result<String, &'static str> {
        self.require_active()?;
        let verified = (|| {
            let (_, ciphertext) = self.target.read()?;
            let current = open(&ciphertext, &self.hash, key, &self.binding)?;
            if current != self.state {
                return Err("authorization_state_mismatch");
            }
            Ok(ciphertext)
        })();
        if verified.is_err() {
            self.retired = true;
        }
        verified
    }

    /// Copy the exact authenticated current ciphertext without replacing an
    /// existing archive or changing the state. The caller validates separation
    /// from configuration/checkpoint directories before supplying the key.
    /// Locks are always acquired state first, archive second. Archive failure
    /// conveys no permission to adopt it as current or to reset history.
    pub fn archive(
        &mut self,
        key: &AuthorizationKey,
        archive: &Path,
    ) -> Result<ArchiveReceipt, &'static str> {
        self.require_active()?;
        let target = Target::open(archive, Role::AuthorizationArchive)?;
        target.require_separate_directory(&self.target.directory)?;
        target.lock()?;
        let ciphertext = self.verified_ciphertext(key)?;
        archive_transfer::retain_ciphertext(&target, &ciphertext)?;
        Ok(ArchiveReceipt {
            revision: self.state.revision(),
            count: self.state.history.len(),
            hash: self.expected_hash(),
        })
    }

    /// Archive a full segment before returning its next encrypted baseline.
    /// This never writes current. The caller independently retains the exact
    /// proposal and digest before explicitly committing or recovering it.
    pub fn prepare_rotation(
        &mut self,
        key: &AuthorizationKey,
        archive: &Path,
    ) -> Result<StateCandidate, &'static str> {
        self.require_active()?;
        if self.state.history.len() != MAX_HISTORY_ENTRIES {
            return Err("authorization_rotation_not_ready");
        }
        self.archive(key, archive)?;
        seal(
            AuthorizationState {
                previous_hash: self.hash,
                base_revision: self.state.revision(),
                previous_segment_hash: self.hash,
                baseline_locked: self.state.locked(),
                baseline_decisions: self.state.effective_decisions()?,
                history: Vec::new(),
            },
            key,
            &self.binding,
        )
    }

    /// The caller has independently retained the candidate and hash before this
    /// method. Replacement failure retires this owner; it never retries using a
    /// possibly stale in-memory snapshot.
    pub fn commit(
        &mut self,
        candidate: &StateCandidate,
        key: &AuthorizationKey,
    ) -> Result<(), &'static str> {
        self.require_active()?;
        let candidate_hash = decode_hash(candidate.hash())?;
        let proposed = open(candidate.ciphertext(), &candidate_hash, key, &self.binding)?;
        require_transition(&self.state, &self.hash, &proposed)?;
        self.verify_current(key)?;
        self.retired = true;
        self.target.replace(candidate.ciphertext.as_bytes())?;
        self.hash = candidate_hash;
        self.state = proposed;
        self.retired = false;
        Ok(())
    }

    /// Explicit forward recovery using the independently retained proposal.
    /// Old files require the exact successor; already-new files are only
    /// synchronized and confirmed. Third states are never replaced.
    pub fn recover(
        path: &Path,
        old_hash: &str,
        new_hash: &str,
        ciphertext: &str,
        key: &AuthorizationKey,
        binding: &[u8; 32],
    ) -> Result<Self, &'static str> {
        let old_hash = decode_hash(old_hash)?;
        let new_hash = decode_hash(new_hash)?;
        if old_hash == new_hash {
            return Err("authorization_state_transition_invalid");
        }
        let proposed = open(ciphertext, &new_hash, key, binding)?;
        if proposed.previous_hash != old_hash || proposed.history.is_empty() {
            return Err("authorization_state_transition_invalid");
        }
        let target = Target::open(path, Role::AuthorizationState)?;
        target.lock()?;
        let (file, installed) = target.read()?;
        let observed = hash(&installed);
        if observed == new_hash {
            // Authenticate even the already-installed branch; knowing the hash
            // alone is not proof that the right owner supplied the right key.
            let current = open(&installed, &new_hash, key, binding)?;
            if current != proposed {
                return Err("authorization_state_mismatch");
            }
            target
                .synchronize(&file)
                .map_err(|_| "authorization_state_unknown")?;
        } else if observed == old_hash {
            let previous = open(&installed, &old_hash, key, binding)?;
            require_transition(&previous, &old_hash, &proposed)?;
            target.replace(ciphertext.as_bytes())?;
        } else {
            return Err("authorization_state_mismatch");
        }
        Ok(Self {
            target,
            binding: *binding,
            hash: new_hash,
            state: proposed,
            retired: false,
        })
    }

    /// Explicitly publish a retained rotation, or confirm it after an unknown
    /// result. Both branches authenticate the complete archived predecessor and
    /// exact baseline transition. Archives are synchronized before current;
    /// there is no cross-directory atomicity, rollback or automatic adoption.
    pub fn commit_rotation(
        path: &Path,
        old_hash: &str,
        new_hash: &str,
        ciphertext: &str,
        key: &AuthorizationKey,
        binding: &[u8; 32],
        archive: &Path,
    ) -> Result<Self, &'static str> {
        let old_hash = decode_hash(old_hash)?;
        let new_hash = decode_hash(new_hash)?;
        if old_hash == new_hash {
            return Err("authorization_state_transition_invalid");
        }
        let proposed = open(ciphertext, &new_hash, key, binding)?;
        let target = Target::open(path, Role::AuthorizationState)?;
        target.lock()?;
        let archived = Target::open(archive, Role::AuthorizationArchive)?;
        archived.require_separate_directory(&target.directory)?;
        archived.lock()?;
        let (archive_file, archive_ciphertext) = archived.read()?;
        let previous = open(&archive_ciphertext, &old_hash, key, binding)?;
        require_rotation(&previous, &old_hash, &proposed)?;
        let (file, installed) = target.read()?;
        let observed = hash(&installed);
        if observed != old_hash && observed != new_hash {
            return Err("authorization_state_mismatch");
        }
        let current = open(&installed, &observed, key, binding)?;
        if (observed == old_hash && current != previous)
            || (observed == new_hash && current != proposed)
        {
            return Err("authorization_state_mismatch");
        }
        archived
            .synchronize(&archive_file)
            .map_err(|_| "authorization_archive_unknown")?;
        if observed == old_hash {
            target.replace(ciphertext.as_bytes())?;
        } else {
            target
                .synchronize(&file)
                .map_err(|_| "authorization_state_unknown")?;
        }
        Ok(Self {
            target,
            binding: *binding,
            hash: new_hash,
            state: proposed,
            retired: false,
        })
    }

    fn require_active(&self) -> Result<(), &'static str> {
        if self.retired {
            Err("authorization_state_retired")
        } else {
            Ok(())
        }
    }
}

fn decode_hash(value: &str) -> Result<[u8; 32], &'static str> {
    parse_hex(value).ok_or("invalid_authorization_state_hash")
}

fn hash(ciphertext: &str) -> [u8; 32] {
    digest(&SHA256, ciphertext.as_bytes())
        .as_ref()
        .try_into()
        .expect("SHA256 has a fixed 32-byte digest")
}

fn require_transition(
    previous: &AuthorizationState,
    previous_hash: &[u8; 32],
    proposed: &AuthorizationState,
) -> Result<(), &'static str> {
    if previous.history.len().checked_add(1) != Some(proposed.history.len())
        || proposed.previous_hash != *previous_hash
        || proposed.base_revision != previous.base_revision
        || proposed.previous_segment_hash != previous.previous_segment_hash
        || proposed.baseline_locked != previous.baseline_locked
        || proposed.baseline_decisions != previous.baseline_decisions
        || !proposed.history.starts_with(&previous.history)
    {
        return Err("authorization_state_transition_invalid");
    }
    // Each dictionary is canonically derived by first reference. An unchanged
    // typed prefix therefore also preserves every prior dictionary index;
    // the one appended event may introduce at most one new key at its end.
    Ok(())
}

fn require_rotation(
    previous: &AuthorizationState,
    previous_hash: &[u8; 32],
    proposed: &AuthorizationState,
) -> Result<(), &'static str> {
    require_segment_baseline(previous, previous_hash, proposed)?;
    if !proposed.history.is_empty() || proposed.previous_hash != *previous_hash {
        return Err("authorization_state_transition_invalid");
    }
    Ok(())
}

/// Both a newly rotated empty segment and a later authenticated successor must
/// preserve the complete preceding segment's effective baseline and ordering.
fn require_segment_baseline(
    previous: &AuthorizationState,
    previous_hash: &[u8; 32],
    proposed: &AuthorizationState,
) -> Result<(), &'static str> {
    if previous.history.len() != MAX_HISTORY_ENTRIES
        || proposed.previous_segment_hash != *previous_hash
        || proposed.base_revision != previous.revision()
        || proposed.baseline_locked != previous.locked()
        || proposed.baseline_decisions != previous.effective_decisions()?
    {
        return Err("authorization_state_transition_invalid");
    }
    Ok(())
}

fn permission_dictionary(state: &AuthorizationState) -> Result<Vec<PermissionKey>, &'static str> {
    let mut dictionary = Vec::new();
    for (key, _) in &state.baseline_decisions {
        if dictionary.contains(key) || dictionary.len() == MAX_DECISIONS {
            return Err("invalid_authorization_state");
        }
        dictionary.push(*key);
    }
    for decision in &state.history {
        if let AuthorizationDecision::Permission { key, .. } = decision
            && !dictionary.contains(key)
        {
            if dictionary.len() == MAX_DECISIONS {
                return Err("authorization_decision_capacity");
            }
            dictionary.push(*key);
        }
    }
    Ok(dictionary)
}

#[cfg(test)]
mod tests;
