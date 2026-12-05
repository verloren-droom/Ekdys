//! Transfer one independently identified encrypted archive without dropping its
//! only verified copy. Current-state authority and runtime grants never move.

use super::{ArchiveReceipt, AuthorizationStateStore, decode_hash, encode_hex, open};
use crate::{
    authorization::sealed::AuthorizationKey,
    private_file::{Role, Target},
};
use std::path::Path;

/// Validate all directory identities before requesting the external key. The
/// transfer also compares its opened source and destination with the held state
/// directory; explicit paths never become a directory scan or deletion policy.
pub fn validate_archive_transfer_location(
    source: &Path,
    destination: &Path,
    state: &Path,
    configuration: &Path,
    checkpoint: &Path,
) -> Result<(), &'static str> {
    let source = Target::open(source, Role::AuthorizationArchive)?;
    let destination = Target::open(destination, Role::AuthorizationArchive)?;
    for target in [&source, &destination] {
        for other in [state, configuration, checkpoint] {
            target.require_separate_from(other)?;
        }
    }
    destination.require_separate_directory(&source.directory)
}

/// Retain exact authenticated ciphertext. Existing copies are synchronized
/// without replacement, and a different target is never adopted or overwritten.
pub(super) fn retain_ciphertext(target: &Target, ciphertext: &str) -> Result<(), &'static str> {
    if target.exists()? {
        let (file, installed) = target.read()?;
        if installed != ciphertext {
            return Err("authorization_archive_exists");
        }
        target
            .synchronize(&file)
            .map_err(|_| "authorization_archive_unknown")
    } else {
        target.create(ciphertext.as_bytes())
    }
}

impl AuthorizationStateStore {
    /// Keep an exact authenticated archive at destination, then release its
    /// source name. The external hash selects the archive; this does not prove
    /// membership in current's entire history chain or authorize history loss.
    ///
    /// Explicit repetition confirms the same final condition after an unknown
    /// result. A missing source is accepted only after destination authentication
    /// and synchronization of both directories, never as default success.
    pub fn transfer_archive(
        &mut self,
        key: &AuthorizationKey,
        expected_archive_hash: &str,
        source: &Path,
        destination: &Path,
    ) -> Result<ArchiveReceipt, &'static str> {
        self.require_active()?;
        let archive_hash = decode_hash(expected_archive_hash)?;
        let source = Target::open(source, Role::AuthorizationArchive)?;
        let destination = Target::open(destination, Role::AuthorizationArchive)?;
        for target in [&source, &destination] {
            target.require_separate_directory(&self.target.directory)?;
        }
        destination.require_separate_directory(&source.directory)?;
        // Fixed nonblocking ownership order: current, source, destination.
        source.lock()?;
        destination.lock()?;
        self.verify_current(key)?;

        let state = if source.exists()? {
            let (file, ciphertext) = source.read()?;
            let state = open(&ciphertext, &archive_hash, key, &self.binding)?;
            retain_ciphertext(&destination, &ciphertext)?;
            source.remove_verified(&file)?;
            state
        } else {
            let (file, ciphertext) = destination.read()?;
            let state = open(&ciphertext, &archive_hash, key, &self.binding)?;
            destination
                .synchronize(&file)
                .and_then(|()| source.directory.sync_all())
                .map_err(|_| "authorization_archive_unknown")?;
            state
        };
        Ok(ArchiveReceipt {
            revision: state.revision(),
            count: state.history().len(),
            hash: encode_hex(&archive_hash),
        })
    }
}
