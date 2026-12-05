//! One immutable, externally selected reference to an encrypted store location.
//!
//! The control owner retains its directory lease and public metadata, never a
//! wrapping root or plaintext data key. The external hash selects this exact
//! reference; it does not certify database freshness or external key custody.

use crate::{
    authorization::sealed::AuthorizationKey,
    bootstrap::snapshot::StorageUnlock,
    encoding::parse_hex,
    private_file::{Role, Target, open_directory},
};
use ekdys_core::parse_json;
use ekdys_storage::{Context, DataKey, Limits, SEALED_KEY_BYTES, SealedKey};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

// The reference is a selected control file. The database target is retained
// only for directory identity checks; Store owns its contents and lifecycle.
type DatabaseLocation = ekdys_private::publication::Target<Role>;

const MAX_PATH_BYTES: usize = 1024;

mod plan;
pub use plan::StorageReferencePlan;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReferenceInput {
    database: String,
    store_id: String,
    namespace: String,
    max_records: u32,
    max_bytes: u64,
    epoch: u64,
    sealed_key: String,
}

impl ReferenceInput {
    fn parse(raw: &str) -> Result<Self, &'static str> {
        serde_json::from_value(parse_json(raw).map_err(|_| "invalid_storage_reference")?)
            .map_err(|_| "invalid_storage_reference")
    }

    fn context(&self, plugin_id: &str) -> Result<Context, &'static str> {
        if self.epoch == 0 {
            return Err("invalid_storage_reference");
        }
        let store_id = parse_hex(&self.store_id)
            .filter(|value| *value != [0; 16])
            .ok_or("invalid_storage_reference")?;
        let limits = Limits::new(self.max_records, self.max_bytes)
            .map_err(|_| "invalid_storage_reference")?;
        Context::new(store_id, plugin_id, &self.namespace, limits)
            .map_err(|_| "invalid_storage_reference")
    }

    fn sealed_key(&self) -> Result<[u8; SEALED_KEY_BYTES], &'static str> {
        parse_hex(&self.sealed_key).ok_or("invalid_storage_reference")
    }
}

/// A fixed database/key reference bound to the already admitted application.
/// Only the reference directory is leased here; Store owns the database lease.
pub struct StorageReference {
    target: Target,
    database: DatabaseLocation,
    database_path: PathBuf,
    expected_hash: [u8; 32],
    context: Context,
    epoch: u64,
    sealed_key: [u8; SEALED_KEY_BYTES],
    sealed_key_hash: [u8; 32],
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    let mut result = [0; 32];
    result.copy_from_slice(digest(&SHA256, bytes).as_ref());
    result
}

fn bounded_path(path: &Path) -> Result<(), &'static str> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_PATH_BYTES || bytes.contains(&0) {
        return Err("storage_reference_invalid_target");
    }
    Ok(())
}

fn same_directory(left: &File, right: &File) -> Result<(), &'static str> {
    let left = left
        .metadata()
        .map_err(|_| "storage_reference_unavailable")?;
    let right = right
        .metadata()
        .map_err(|_| "storage_reference_unavailable")?;
    if (left.dev(), left.ino()) != (right.dev(), right.ino()) {
        return Err("storage_reference_invalid_target");
    }
    Ok(())
}

/// Resolve against the retained reference directory, keeping the supplied
/// spelling in the JSON while validating actual directory identities once.
fn database_location(
    reference_path: &Path,
    target: &Target,
    supplied_database: &Path,
) -> Result<(DatabaseLocation, PathBuf), &'static str> {
    let parent = reference_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()
        .map_err(|_| "storage_reference_unavailable")?;
    let fixed_parent = open_directory(&parent, Role::StorageReference)?;
    same_directory(&target.directory, &fixed_parent)?;
    bounded_path(supplied_database)?;
    let supplied_database = if supplied_database.is_absolute() {
        supplied_database.to_path_buf()
    } else {
        parent.join(supplied_database)
    };
    // Validate the supplied parent before canonicalizing, preserving the
    // shared rule that a final directory symlink is never an accepted path.
    let database = DatabaseLocation::open(&supplied_database, Role::StorageReference)?;
    target.require_separate_directory(&database.directory)?;
    let database_parent = supplied_database
        .parent()
        .ok_or("storage_reference_invalid_target")?
        .canonicalize()
        .map_err(|_| "storage_reference_unavailable")?;
    let fixed_database_parent = open_directory(&database_parent, Role::StorageReference)?;
    same_directory(&database.directory, &fixed_database_parent)?;
    let database_path = database_parent.join(
        supplied_database
            .file_name()
            .ok_or("storage_reference_invalid_target")?,
    );
    bounded_path(&database_path)?;
    if database_path.to_str().is_none() {
        return Err("storage_reference_invalid_target");
    }
    Ok((database, database_path))
}

fn pinned_text(target: &Target, expected_hash: &[u8; 32]) -> Result<String, &'static str> {
    let (_, raw) = target.read()?;
    // Verify the complete file before parsing any path, limit or key material.
    if hash(raw.as_bytes()) != *expected_hash {
        return Err("storage_reference_mismatch");
    }
    Ok(raw)
}

impl StorageReference {
    /// Load a private bounded JSON reference using an independently held hash.
    /// The caller supplies the plugin ID from the admitted package, never JSON.
    /// Relative database paths resolve against this reference's parent directory.
    pub fn load(path: &Path, expected_hash: &str, plugin_id: &str) -> Result<Self, &'static str> {
        let expected_hash = parse_hex(expected_hash).ok_or("invalid_storage_reference_hash")?;
        bounded_path(path)?;
        let target = Target::open(path, Role::StorageReference)?;
        target.lock()?;
        let raw = pinned_text(&target, &expected_hash)?;
        let input = ReferenceInput::parse(&raw)?;
        let context = input.context(plugin_id)?;
        let sealed_key = input.sealed_key()?;
        let (database, database_path) =
            database_location(path, &target, Path::new(&input.database))?;

        Ok(Self {
            target,
            database,
            database_path,
            expected_hash,
            context,
            epoch: input.epoch,
            sealed_key_hash: hash(&sealed_key),
            sealed_key,
        })
    }

    /// Keep both directories separate from each other deployment owner.
    /// This observes the other directory without acquiring another lease.
    pub fn require_separate_from(&self, other_path: &Path) -> Result<(), &'static str> {
        self.target.require_separate_from(other_path)?;
        self.database.require_separate_from(other_path)
    }

    /// Compare retained directory identities without reopening an owner's path.
    pub(crate) fn require_separate_directory(&self, other: &File) -> Result<(), &'static str> {
        self.target.require_separate_directory(other)?;
        self.database.require_separate_directory(other)
    }

    pub(crate) fn require_separate_reference(&self, other: &Self) -> Result<(), &'static str> {
        self.require_separate_directory(&other.target.directory)?;
        self.require_separate_directory(&other.database.directory)
    }

    pub fn database_path(&self) -> &Path {
        &self.database_path
    }

    pub fn context(&self) -> &Context {
        &self.context
    }

    /// Reauthenticate the original startup snapshot and consume its temporary
    /// root only for this exact reference. No root is returned to the caller.
    pub fn unseal_credentials(
        &self,
        unlock: &StorageUnlock,
        wrapping_key: &AuthorizationKey,
    ) -> Result<DataKey, &'static str> {
        if parse_hex::<32>(&unlock.reference_hash()) != Some(self.expected_hash) {
            return Err("startup_credentials_storage_mismatch");
        }
        self.unseal(unlock.root(wrapping_key)?)
    }

    /// Recheck the original private reference and pin before consuming a fresh
    /// root. Authentication yields one opaque key, without granting permission.
    pub fn unseal(&self, root: Zeroizing<[u8; 32]>) -> Result<DataKey, &'static str> {
        pinned_text(&self.target, &self.expected_hash)?;
        let current_database_parent = open_directory(
            self.database_path
                .parent()
                .ok_or("storage_reference_invalid_target")?,
            Role::StorageReference,
        )?;
        same_directory(&self.database.directory, &current_database_parent)?;
        SealedKey::open(
            &self.sealed_key,
            &self.sealed_key_hash,
            root,
            &self.context,
            self.epoch,
        )
    }
}

#[cfg(test)]
mod tests;
