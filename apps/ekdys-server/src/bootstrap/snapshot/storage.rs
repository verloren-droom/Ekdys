//! Explicitly select an authenticated replacement storage reference while
//! keeping the original startup trust, expectations and authorization key.
//! Database copying, handoff and current-selection authority remain external.

use super::*;
use crate::bootstrap::storage::{StorageReference, StorageReferencePlan};

/// Public locations and the independently selected target reference. The
/// source reference hash comes only from the authenticated startup snapshot.
pub struct StartupStorageUpdate<'a> {
    source_reference: &'a Path,
    target_reference: &'a Path,
    target_hash: [u8; 32],
    plugin_id: &'a str,
}

impl<'a> StartupStorageUpdate<'a> {
    /// Check public arguments before the controller requests either key.
    /// The trusted caller supplies the intended plugin, never reference JSON.
    pub fn new(
        source_reference: &'a Path,
        target_reference: &'a Path,
        target_hash: &str,
        plugin_id: &'a str,
    ) -> Result<Self, &'static str> {
        let target_hash = parse_hex(target_hash)
            .filter(|hash| *hash != [0; 32])
            .ok_or("invalid_storage_reference_hash")?;
        if !ekdys_core::valid_plugin_id(plugin_id) {
            return Err("invalid_storage_reference");
        }
        StorageReferencePlan::validate_destination(source_reference)?;
        StorageReferencePlan::validate_destination(target_reference)?;
        Ok(Self {
            source_reference,
            target_reference,
            target_hash,
            plugin_id,
        })
    }
}

/// Retain a separate startup snapshot selecting an authenticated storage target
/// with the same complete Context. This verifies both sealed keys but never
/// opens either database, grants a Host permission, or proves a prior handoff.
pub fn update_storage(
    source: &Path,
    expected_hash: &str,
    deployment_id: &str,
    destination: &Path,
    update: StartupStorageUpdate<'_>,
    wrapping_key: &AuthorizationKey,
    target_root: Zeroizing<[u8; 32]>,
) -> Result<String, &'static str> {
    let expected = parse_hex::<32>(expected_hash).ok_or("invalid_startup_credentials_hash")?;
    let binding = deployment_binding(deployment_id)?;
    validate_wrapping_key(wrapping_key)?;
    if *target_root == [0; 32] {
        return Err("invalid_startup_credentials_storage");
    }
    if wrapping_key.matches_key(&target_root) {
        return Err("startup_credentials_key_reuse");
    }
    let source_target = Target::open(source, Role::StartupCredentials)?;
    let destination_target = Target::open(destination, Role::StartupCredentials)?;
    source_target.require_separate_directory(&destination_target.directory)?;
    // Observe public reference directories before taking their leases, so an
    // alias of our own snapshot owner is rejected without reacquiring its lock.
    for reference in [update.source_reference, update.target_reference] {
        source_target.require_separate_from(reference)?;
        destination_target.require_separate_from(reference)?;
    }
    // Every lease is nonblocking and held until the destination is retained or
    // confirmed. The controller owns the later output receipt.
    source_target.lock()?;
    destination_target.lock()?;
    let mut plaintext = read(
        &source_target,
        &expected,
        wrapping_key,
        &binding,
        Purpose::Startup,
    )?;
    if plaintext[STORAGE_TAG] != 1 {
        return Err("startup_credentials_storage_required");
    }
    let authorization_key: &[u8; 32] = plaintext[AUTHORIZATION_KEY]
        .try_into()
        .map_err(|_| "invalid_startup_credentials")?;
    if bool::from(authorization_key.as_slice().ct_eq(target_root.as_ref())) {
        return Err("startup_credentials_key_reuse");
    }
    let source_reference = StorageReference::load(
        update.source_reference,
        &encode_hex(&plaintext[STORAGE_REFERENCE]),
        update.plugin_id,
    )?;
    for owner in [&source_target, &destination_target] {
        source_reference.require_separate_directory(&owner.directory)?;
    }
    source_reference.require_separate_from(update.target_reference)?;
    let target_reference = StorageReference::load(
        update.target_reference,
        &encode_hex(&update.target_hash),
        update.plugin_id,
    )?;
    for owner in [&source_target, &destination_target] {
        target_reference.require_separate_directory(&owner.directory)?;
    }
    source_reference.require_separate_reference(&target_reference)?;
    if source_reference.context() != target_reference.context() {
        return Err("storage_key_context_failed");
    }
    let mut source_root = Zeroizing::new([0; 32]);
    source_root.copy_from_slice(&plaintext[STORAGE_ROOT]);
    drop(source_reference.unseal(source_root)?);
    plaintext[STORAGE_REFERENCE].copy_from_slice(&update.target_hash);
    plaintext[STORAGE_ROOT].copy_from_slice(target_root.as_ref());
    drop(target_reference.unseal(target_root)?);
    retain(
        &destination_target,
        wrapping_key,
        &binding,
        plaintext,
        Purpose::Startup,
    )
}
