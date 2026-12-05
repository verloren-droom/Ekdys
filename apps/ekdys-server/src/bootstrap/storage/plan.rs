//! Explicit initialization and confirmation; normal loads still need an
//! independently retained hash. Neither operation establishes a current owner.

use super::{
    Context, ReferenceInput, Role, SEALED_KEY_BYTES, SealedKey, Target, bounded_path,
    database_location, hash,
};
use crate::{encoding::encode_hex, private_file::MAX_STORAGE_REFERENCE_BYTES};
use std::{os::unix::ffi::OsStrExt, path::Path};
use zeroize::Zeroizing;

/// Public initialization metadata. The trusted caller supplies the intended
/// Context, including its plugin; constructing this plan grants no capability.
pub struct StorageReferencePlan {
    database: String,
    context: Context,
    epoch: u64,
}

impl StorageReferencePlan {
    /// Validate all public values before the controller requests the root.
    /// Relative paths remain relative to the eventual reference's directory.
    pub fn new(database: &Path, context: Context, epoch: u64) -> Result<Self, &'static str> {
        Self::validate_destination(database)?;
        let database = database
            .to_str()
            .ok_or("storage_reference_invalid_target")?
            .to_owned();
        if epoch == 0 {
            return Err("storage_key_epoch_invalid");
        }
        let plan = Self {
            database,
            context,
            epoch,
        };
        // Hex encoding is always fixed length. Public path escaping can expand
        // JSON, so check the exact serialized budget before requesting the root.
        plan.encode(&[0; SEALED_KEY_BYTES])?;
        Ok(plan)
    }

    /// Check a public destination spelling without opening or leasing it.
    pub fn validate_destination(path: &Path) -> Result<(), &'static str> {
        bounded_path(path)?;
        let bytes = path.as_os_str().as_bytes();
        if path.to_str().is_none()
            || path.file_name().is_none()
            || bytes.ends_with(b"/")
            || bytes.ends_with(b"/.")
            || bytes.ends_with(b"/..")
        {
            return Err("storage_reference_invalid_target");
        }
        Ok(())
    }

    /// Retain a new random DEK's encrypted reference without creating a
    /// database. Existing references or database names are never adopted.
    /// The caller must retain this result independently before creating a Store.
    pub fn create(&self, path: &Path, root: Zeroizing<[u8; 32]>) -> Result<String, &'static str> {
        Self::validate_destination(path)?;
        let target = Target::open(path, Role::StorageReference)?;
        target.lock()?;
        if target.exists()? {
            return Err("storage_reference_exists");
        }
        let (database, _) = database_location(path, &target, Path::new(&self.database))?;
        // Fixed reference -> database order, both nonblocking. This short lease
        // prevents cooperating Store owners from creating the name meanwhile.
        database.lock()?;
        if database.exists()? {
            return Err("storage_exists");
        }
        let sealed_key = SealedKey::generate(root, &self.context, self.epoch)?;
        let raw = self.encode(sealed_key.as_bytes())?;
        target.create(raw.as_bytes())?;
        Ok(encode_hex(&hash(raw.as_bytes())))
    }

    fn encode(&self, sealed_key: &[u8]) -> Result<String, &'static str> {
        let input = ReferenceInput {
            database: self.database.clone(),
            store_id: encode_hex(self.context.store_id()),
            namespace: self.context.namespace().to_owned(),
            max_records: self.context.limits().max_records(),
            max_bytes: self.context.limits().max_bytes(),
            epoch: self.epoch,
            sealed_key: encode_hex(sealed_key),
        };
        let raw = serde_json::to_string(&input).map_err(|_| "storage_reference_failed")?;
        if raw.len() > MAX_STORAGE_REFERENCE_BYTES {
            return Err("invalid_storage_reference");
        }
        Ok(raw)
    }

    /// Confirm only the existing authenticated reference under the same public
    /// plan and root; do not generate, replace or open a database. The returned
    /// hash is an initialization receipt, not proof of global freshness.
    pub fn confirm(&self, path: &Path, root: Zeroizing<[u8; 32]>) -> Result<String, &'static str> {
        Self::validate_destination(path)?;
        let target = Target::open(path, Role::StorageReference)?;
        target.lock()?;
        let (file, raw) = target.read()?;
        let input = ReferenceInput::parse(&raw)?;
        let context = input.context(self.context.plugin())?;
        let sealed_key = input.sealed_key()?;
        // The sealed key authenticates Context and epoch, not the JSON path.
        // Every public value must independently match the caller's fixed plan.
        if input.database != self.database || context != self.context || input.epoch != self.epoch {
            return Err("storage_reference_mismatch");
        }
        let _location = database_location(path, &target, Path::new(&input.database))?;
        let key = SealedKey::open(&sealed_key, &hash(&sealed_key), root, &context, input.epoch)?;
        drop(key);
        target
            .synchronize(&file)
            .map_err(|_| "storage_reference_unknown")?;
        Ok(encode_hex(&hash(raw.as_bytes())))
    }
}
