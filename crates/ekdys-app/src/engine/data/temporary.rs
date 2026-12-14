//! One application lifetime, isolated by the authenticated request subject.
//! The actor retains every key and ciphertext. Worker jobs receive neither.
use super::Outcome;
use ekdys_core::{Capability, Host};
use ekdys_protection::{Compression, KeyOwner, ProtectionError, RecordStore};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

const MAX_PER_SUBJECT: usize = 16;
const MAX_PER_APPLICATION: usize = 1024;

#[derive(Default)]
pub(in super::super) struct TemporaryRecords {
    subjects: BTreeMap<String, BTreeMap<String, Entry>>,
    count: usize,
}

struct Entry {
    key: KeyOwner,
    store: RecordStore,
}

impl Entry {
    fn new(host: &Host, plugin: &str, record: &str) -> Result<Self, ProtectionError> {
        let mut key = KeyOwner::new()?;
        let store = RecordStore::new(host, &mut key, plugin, record)?;
        key.unlock()?;
        Ok(Self { key, store })
    }

    fn write(
        &mut self,
        host: &Host,
        expected: Option<u64>,
        value: &str,
        current: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<u64, &'static str> {
        if self.store.revision() != expected.unwrap_or(0) {
            return Err("storage_revision_conflict");
        }
        if self.store.revision() == i64::MAX as u64 {
            return Err("storage_revision_exhausted");
        }
        let pending = self
            .store
            .begin_write(host, &mut self.key, value.as_bytes(), Compression::Disabled)
            .map_err(ProtectionError::code)?;
        current()?;
        self.store
            .commit_write(host, &self.key, pending)
            .map_err(ProtectionError::code)
    }
}

impl TemporaryRecords {
    pub(super) fn read(
        &self,
        host: &Host,
        plugin: &str,
        subject: &str,
        record: &str,
        current: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<Outcome, &'static str> {
        let entry = self
            .subjects
            .get(subject)
            .and_then(|records| records.get(record));
        let (revision, value) = if let Some(entry) = entry {
            let pending = entry
                .store
                .begin_read(host, &entry.key)
                .map_err(ProtectionError::code)?;
            current()?;
            let mut bytes = entry
                .store
                .finish_read(host, &entry.key, pending)
                .map_err(ProtectionError::code)?;
            let text = String::from_utf8(std::mem::take(&mut *bytes))
                .expect("only authenticated UTF-8 writes enter temporary storage");
            (
                Some(entry.store.revision().to_string()),
                Some(Zeroizing::new(text)),
            )
        } else {
            // Absence is also a read result and requires the same authorization.
            let ticket = host
                .begin_call(plugin, Capability::RecordRead)
                .map_err(|error| error.code())?;
            current()?;
            host.finish_call(plugin, ticket, Capability::RecordRead)
                .map_err(|error| error.code())?;
            (None, None)
        };
        Ok(Outcome::Read {
            operation: "read_temporary",
            revision,
            value,
        })
    }

    pub(super) fn write(
        &mut self,
        host: &Host,
        plugin: &str,
        subject: &str,
        record: String,
        update: (Option<u64>, &str),
        current: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<Outcome, &'static str> {
        host.check_call(plugin, Capability::RecordWrite)
            .map_err(|error| error.code())?;
        let (expected, value) = update;
        let records = self.subjects.get_mut(subject);
        let full = records
            .as_ref()
            .is_some_and(|items| items.len() >= MAX_PER_SUBJECT);
        let revision = if let Some(entry) = records.and_then(|items| items.get_mut(&record)) {
            entry.write(host, expected, value, current)?
        } else {
            if expected.is_some() {
                return Err("storage_revision_conflict");
            }
            if self.count >= MAX_PER_APPLICATION || full {
                return Err("storage_quota_exceeded");
            }
            // Publish both maps only after a successful first write. Failures
            // never reserve an empty subject or consume the record quota.
            let mut entry = Entry::new(host, plugin, &record).map_err(ProtectionError::code)?;
            let revision = entry.write(host, expected, value, current)?;
            self.subjects
                .entry(subject.to_owned())
                .or_default()
                .insert(record, entry);
            self.count += 1;
            revision
        };
        Ok(Outcome::Committed {
            operation: "write_temporary",
            revision: revision.to_string(),
            value: None,
        })
    }
}
