//! Trusted Rust assembly of the original Host and one optional encrypted store.
//! The data dispatcher borrows this store; root and reference owners stay separate.
//! Plugins receive record operations, never a path, SQL or database handle.

use super::Engine;
use ekdys_core::Capability;
use ekdys_storage::{BackupReceipt, Compression, Context, DataKey, Record, Store};
use std::path::Path;

impl Engine {
    fn storage_context(&self, context: &Context) -> Result<u64, &'static str> {
        if self.storage.is_some() {
            return Err("storage_attached");
        }
        if context.plugin() != self.app.manifest().name {
            return Err("storage_wrong_application");
        }
        if !self.app.manifest().permissions.iter().any(|permission| {
            matches!(
                permission.capability,
                Capability::StorageRead | Capability::StorageWrite
            )
        }) {
            return Err("permission_undeclared");
        }
        self.storage_generation.checked_add(1).ok_or("storage_generation_exhausted")
    }

    /// Create only after the trusted owner has retained the sealed key and its
    /// independent expectations. The original Host must authorize the write.
    pub fn create_storage(
        &mut self,
        path: &Path,
        key: DataKey,
        context: Context,
    ) -> Result<(), &'static str> {
        self.clear_uploads();
        let generation = self.storage_context(&context)?;
        self.storage = Some(Store::create(path, key, context, &self.host)?);
        self.storage_generation = generation;
        Ok(())
    }

    /// Authenticate an existing database without granting any permission.
    pub fn open_storage(
        &mut self,
        path: &Path,
        key: DataKey,
        context: Context,
    ) -> Result<(), &'static str> {
        self.clear_uploads();
        let generation = self.storage_context(&context)?;
        self.storage = Some(Store::open(path, key, context, &self.host)?);
        self.storage_generation = generation;
        Ok(())
    }

    /// Read and final authorization share the same Host and exclusive owner.
    pub fn read_storage(&mut self, id: &str) -> Result<Option<Record>, &'static str> {
        self.storage
            .as_mut()
            .ok_or("storage_unavailable")?
            .begin_read(&self.host, id)?
            .finish(&self.host)
    }

    /// A successful storage commit does not publish or acknowledge an event.
    /// Only trusted Rust selects compression after establishing an independent
    /// data boundary; public/plugin-controlled writes always disable it.
    pub fn write_storage(
        &mut self,
        id: &str,
        expected: Option<u64>,
        value: &[u8],
        compression: Compression,
    ) -> Result<u64, &'static str> {
        self.storage
            .as_mut()
            .ok_or("storage_unavailable")?
            .begin_write(&self.host, id, expected, value, compression)?
            .commit(&self.host)
    }

    /// Reopen the locked connection with newly authenticated material. Host
    /// unlock and explicit permission approvals remain separate operations.
    pub fn unlock_storage(&mut self, key: DataKey) -> Result<(), &'static str> {
        self.clear_uploads();
        self.storage
            .as_mut()
            .ok_or("storage_unavailable")?
            .unlock(key, &self.host)
    }

    /// Commit and explicitly close a complete encrypted destination. The source
    /// remains attached; selecting a new current reference is an external step.
    pub fn copy_storage(
        &mut self,
        path: &Path,
        key: DataKey,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), &'static str> {
        self.storage
            .as_mut()
            .ok_or("storage_unavailable")?
            .begin_copy(&self.host, path, key, cancelled)?
            .commit(&self.host)?
            .close()
            .map_err(|_| "storage_copy_committed_close_failed")
    }

    /// Produce a closed standalone ciphertext and its public integrity receipt.
    /// Selecting and retaining the complete recovery set stays external.
    pub fn backup_storage(
        &mut self,
        path: &Path,
        key: DataKey,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<BackupReceipt, &'static str> {
        self.storage
            .as_mut()
            .ok_or("storage_unavailable")?
            .begin_copy(&self.host, path, key, cancelled)?
            .commit_backup(&self.host)
    }

    /// Verify an existing copy and permanently close this process's source.
    /// A trusted external owner selects the target for a fresh startup; this
    /// Engine never accepts new target writes before that selection is durable.
    pub fn handoff_storage(
        &mut self,
        path: &Path,
        key: DataKey,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), &'static str> {
        self.clear_uploads();
        self.storage
            .as_mut()
            .ok_or("storage_unavailable")?
            .begin_handoff(&self.host, path, key, cancelled)?
            .commit(&self.host)
    }

    /// Explicit close reports failure before the owning Engine is discarded.
    pub fn close_storage(&mut self) -> Result<(), &'static str> {
        self.clear_uploads();
        self.storage
            .as_mut()
            .ok_or("storage_unavailable")?
            .close()?;
        drop(self.storage.take());
        Ok(())
    }

    pub fn close_attached_storage(&mut self) -> Result<(), &'static str> {
        if self.storage.is_some() {
            self.close_storage()?;
        }
        Ok(())
    }

    /// Called after the original Host is locked and work invalidated. Failure
    /// leaves Host locked; Store retains its original retirement/lease rules.
    pub(super) fn lock_attached_storage(&mut self) -> Result<(), &'static str> {
        self.clear_uploads();
        if let Some(store) = self.storage.as_mut() {
            store.lock()?;
        }
        Ok(())
    }
}
