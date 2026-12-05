//! Create-only event records share the original Store, quota and transaction owner.

use super::{PendingRead, PendingWrite, Store};
use crate::{Compression, Result, model::valid_identifier};
use ekdys_core::Host;
use ring::digest::{Context, SHA256};

/// A stable event key bound to an exact package and trusted subject.
/// The internal record address cannot be selected by a public record operation.
pub struct EventKey {
    record_id: String,
}

impl EventKey {
    pub fn new(package_hash: [u8; 32], subject: &str, key: [u8; 16]) -> Result<Self> {
        if package_hash == [0; 32] || key == [0; 16] || !valid_identifier(subject) {
            return Err("storage_invalid_event_key");
        }
        let mut digest = Context::new(&SHA256);
        digest.update(b"Ekdys persistent event key\0\x01");
        for field in [package_hash.as_slice(), subject.as_bytes(), key.as_slice()] {
            digest.update(&(field.len() as u64).to_be_bytes());
            digest.update(field);
        }
        let mut record_id = String::with_capacity(65);
        record_id.push('!');
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for byte in digest.finish().as_ref() {
            record_id.push(char::from(HEX[usize::from(byte >> 4)]));
            record_id.push(char::from(HEX[usize::from(byte & 15)]));
        }
        Ok(Self { record_id })
    }
}

impl Store {
    /// The final original StorageRead check gates delivery of the event bytes.
    pub fn begin_event_read(&mut self, host: &Host, key: &EventKey) -> Result<PendingRead<'_>> {
        self.begin_record_read(host, &key.record_id)
    }

    /// An event key is immutable after its first successful commit.
    /// Conflicting or repeated creation preserves the committed record.
    pub fn begin_event_write(
        &mut self,
        host: &Host,
        key: &EventKey,
        value: &[u8],
    ) -> Result<PendingWrite<'_>> {
        self.begin_record_write(host, &key.record_id, None, value, Compression::Disabled)
    }
}

#[cfg(test)]
mod tests;
