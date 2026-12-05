//! Explicit offline verification of every complete predecessor of one current
//! segment. Normal startup never scans or replays retained historical files.

use super::{AuthorizationStateStore, MAX_HISTORY_ENTRIES, open, require_segment_baseline};
use crate::{
    authorization::sealed::AuthorizationKey,
    private_file::{Role, Target},
};
use std::{os::unix::fs::MetadataExt, path::Path};

/// Bound one complete historical verification, not the state's lifetime or its
/// normal startup. Larger collections require an explicitly designed workflow.
pub const MAX_HISTORY_ARCHIVES: usize = 256;

/// Metadata for one fully authenticated chain. It conveys neither permission
/// grants nor proof that an external provider selected the globally latest root.
pub struct HistoryReceipt {
    revision: u64,
    archive_count: usize,
    events: u64,
    hash: String,
}

impl HistoryReceipt {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn archive_count(&self) -> usize {
        self.archive_count
    }

    pub fn events(&self) -> u64 {
        self.events
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }
}

fn directory_identity(target: &Target) -> Result<(u64, u64), &'static str> {
    let metadata = target
        .directory
        .metadata()
        .map_err(|_| "authorization_archive_unavailable")?;
    Ok((metadata.dev(), metadata.ino()))
}

fn require_same_directory(target: &Target, identity: (u64, u64)) -> Result<(), &'static str> {
    if directory_identity(target)? != identity {
        return Err("authorization_history_invalid_target");
    }
    Ok(())
}

/// Check explicit public locations before requesting the key. All selected
/// archives must share one actual private directory, separate from each current
/// owner. No archive content or directory listing is read by this preparation.
pub fn validate_history_locations(
    archives: &[&Path],
    owners: &[&Path],
) -> Result<(), &'static str> {
    if archives.len() > MAX_HISTORY_ARCHIVES {
        return Err("authorization_history_capacity");
    }
    let mut directory = None;
    for archive in archives {
        let target = Target::open(archive, Role::AuthorizationArchive)?;
        for other in owners {
            target.require_separate_from(other)?;
        }
        if let Some(identity) = directory {
            require_same_directory(&target, identity)?;
        } else {
            directory = Some(directory_identity(&target)?);
        }
    }
    Ok(())
}

impl AuthorizationStateStore {
    /// Authenticate an exact newest-to-oldest list back to the initial segment.
    /// The current lease and a single archive-directory lease span verification;
    /// only two temporary decoded segments and one archive file are retained at
    /// a time, in addition to the original current owner's bounded state.
    /// This never changes current, archives, expectations, grants or retirement
    /// policy. Archive failures leave a healthy current owner usable.
    pub fn verify_history(
        &mut self,
        key: &AuthorizationKey,
        archives: &[&Path],
    ) -> Result<HistoryReceipt, &'static str> {
        self.require_active()?;
        if archives.len() > MAX_HISTORY_ARCHIVES {
            return Err("authorization_history_capacity");
        }
        self.verify_current(key)?;
        let expected = (self.state.base_revision - 1) / MAX_HISTORY_ENTRIES as u64;
        if expected > MAX_HISTORY_ARCHIVES as u64 {
            return Err("authorization_history_capacity");
        }
        if archives.len() as u64 != expected {
            return Err("authorization_history_incomplete");
        }
        let mut successor = self.state.clone();
        if let Some(first) = archives.first() {
            let owner = Target::open(first, Role::AuthorizationArchive)?;
            owner.require_separate_directory(&self.target.directory)?;
            owner.lock()?;
            let directory = directory_identity(&owner)?;
            let mut files = Vec::with_capacity(archives.len());
            for archive in archives {
                let target = Target::open(archive, Role::AuthorizationArchive)?;
                require_same_directory(&target, directory)?;
                let (file, ciphertext) = target.read()?;
                let metadata = file
                    .metadata()
                    .map_err(|_| "authorization_archive_unavailable")?;
                let identity = (metadata.dev(), metadata.ino());
                if files.contains(&identity) {
                    return Err("authorization_history_invalid_target");
                }
                files.push(identity);
                let expected_hash = successor.previous_segment_hash;
                let previous = open(&ciphertext, &expected_hash, key, &self.binding)?;
                require_segment_baseline(&previous, &expected_hash, &successor)
                    .map_err(|_| "authorization_history_transition_invalid")?;
                successor = previous;
            }
            if successor.base_revision != 1 || successor.previous_segment_hash != [0; 32] {
                return Err("authorization_history_transition_invalid");
            }
            // The archive lease is still held while the current owner performs
            // its final authentication; no successful read becomes new current.
            self.verify_current(key)?;
        }
        // With no predecessors there was no archive I/O after the initial
        // current authentication, so it already gates this immediate receipt.
        let revision = self.state.revision();
        Ok(HistoryReceipt {
            revision,
            archive_count: archives.len(),
            events: revision - 1,
            hash: self.expected_hash(),
        })
    }
}

#[cfg(test)]
mod tests;
