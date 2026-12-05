use crate::{
    CommittedRecord, Compression, KeyOwner, MAX_PLAINTEXT_BYTES, Operation, PendingRead,
    PendingWrite, ProtectionError, RecordStore, codec,
};
use ekdys_core::{Capability, Host};
use std::sync::atomic::{AtomicU64, Ordering};
use zeroize::Zeroizing;

static NEXT_STORE: AtomicU64 = AtomicU64::new(1);

impl RecordStore {
    /// Creation does not grant access. The installed manifest validates the ID.
    pub fn new(
        host: &Host,
        owner: &mut KeyOwner,
        plugin: &str,
        record_id: &str,
    ) -> Result<Self, ProtectionError> {
        validate_record(record_id)?;
        host.status(plugin)?;
        if owner.bound {
            return Err(ProtectionError::KeyOwnerBound);
        }
        let identity = NEXT_STORE
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| ProtectionError::GenerationExhausted)?;
        let store = Self {
            identity,
            host_identity: host.identity(),
            key_owner_identity: owner.identity,
            plugin: plugin.to_owned(),
            associated_data: associated_data(plugin, record_id),
            current: None,
        };
        owner.bound = true;
        Ok(store)
    }

    pub fn begin_write(
        &self,
        host: &Host,
        owner: &mut KeyOwner,
        plaintext: &[u8],
        compression: Compression,
    ) -> Result<PendingWrite, ProtectionError> {
        if plaintext.len() > MAX_PLAINTEXT_BYTES {
            return Err(ProtectionError::InvalidInput);
        }
        let operation = self.begin(host, owner, Capability::RecordWrite)?;
        operation
            .revision
            .checked_add(1)
            .ok_or(ProtectionError::RevisionExhausted)?;
        let encoded = codec::encode(plaintext, compression)?;
        let record = owner.key.seal(&self.associated_data, encoded)?;
        Ok(PendingWrite { operation, record })
    }

    /// Validate and replace the sole current record under exclusive ownership.
    /// A conflict consumes the candidate and leaves the committed record intact.
    pub fn commit_write(
        &mut self,
        host: &Host,
        owner: &KeyOwner,
        pending: PendingWrite,
    ) -> Result<u64, ProtectionError> {
        self.finish(host, owner, pending.operation, Capability::RecordWrite)?;
        let revision = self
            .revision()
            .checked_add(1)
            .ok_or(ProtectionError::RevisionExhausted)?;
        // No fallible work follows replacement: a failed result never means
        // that a new record has nevertheless become current.
        self.current = Some(CommittedRecord {
            revision,
            protected: pending.record,
        });
        Ok(revision)
    }

    pub fn begin_read(
        &self,
        host: &Host,
        owner: &KeyOwner,
    ) -> Result<PendingRead, ProtectionError> {
        let operation = self.begin(host, owner, Capability::RecordRead)?;
        let current = self
            .current
            .as_ref()
            .ok_or(ProtectionError::RecordMissing)?;
        let encoded = owner.key.open(&self.associated_data, &current.protected)?;
        let plaintext = codec::decode(encoded)?;
        Ok(PendingRead {
            operation,
            plaintext,
        })
    }

    /// Only this step releases plaintext; later locking cannot recall it.
    pub fn finish_read(
        &self,
        host: &Host,
        owner: &KeyOwner,
        pending: PendingRead,
    ) -> Result<Zeroizing<Vec<u8>>, ProtectionError> {
        self.finish(host, owner, pending.operation, Capability::RecordRead)?;
        Ok(pending.plaintext)
    }

    fn begin(
        &self,
        host: &Host,
        owner: &KeyOwner,
        capability: Capability,
    ) -> Result<Operation, ProtectionError> {
        self.validate_owner(owner)?;
        self.validate_host(host)?;
        Ok(Operation {
            store_identity: self.identity,
            epoch: owner.epoch,
            revision: self.revision(),
            ticket: host.begin_call(&self.plugin, capability)?,
        })
    }

    fn finish(
        &self,
        host: &Host,
        owner: &KeyOwner,
        operation: Operation,
        capability: Capability,
    ) -> Result<(), ProtectionError> {
        if operation.store_identity != self.identity {
            return Err(ProtectionError::StaleOperation);
        }
        self.validate_owner(owner)?;
        if operation.epoch != owner.epoch {
            return Err(ProtectionError::StaleOperation);
        }
        self.validate_host(host)?;
        host.finish_call(&self.plugin, operation.ticket, capability)?;
        if operation.revision != self.revision() {
            return Err(ProtectionError::RevisionConflict);
        }
        Ok(())
    }

    fn validate_owner(&self, owner: &KeyOwner) -> Result<(), ProtectionError> {
        if owner.identity != self.key_owner_identity {
            return Err(ProtectionError::WrongKeyOwner);
        }
        if !owner.unlocked {
            return Err(ProtectionError::Locked);
        }
        Ok(())
    }

    fn validate_host(&self, host: &Host) -> Result<(), ProtectionError> {
        if host.identity() != self.host_identity {
            return Err(ProtectionError::WrongHost);
        }
        Ok(())
    }

    fn revision(&self) -> u64 {
        self.current.as_ref().map_or(0, |record| record.revision)
    }
}

fn associated_data(plugin: &str, record_id: &str) -> Vec<u8> {
    const DOMAIN: &[u8] = b"Ekdys M1 memory protection";
    let mut data = Vec::with_capacity(DOMAIN.len() + 1 + 2 + plugin.len() + 2 + record_id.len());
    data.extend_from_slice(DOMAIN);
    data.push(1);
    for field in [plugin.as_bytes(), record_id.as_bytes()] {
        // The installed manifest and validate_record enforce smaller limits.
        data.extend_from_slice(&(field.len() as u16).to_be_bytes());
        data.extend_from_slice(field);
    }
    data
}

fn validate_record(record: &str) -> Result<(), ProtectionError> {
    if record.is_empty()
        || record.len() > 64
        || !record
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-".contains(&byte))
    {
        return Err(ProtectionError::InvalidInput);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
