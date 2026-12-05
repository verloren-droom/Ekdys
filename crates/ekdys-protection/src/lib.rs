//! In-memory record protection and a bounded record codec for authenticated owners.
//! Key ownership is independent of record ownership, not a production key store or OS sandbox.

pub mod codec;
mod key;
mod key_owner;
mod record_store;

use ekdys_core::{CallTicket, HostError, HostIdentity};
use std::fmt;
use zeroize::Zeroizing;

pub const MAX_PLAINTEXT_BYTES: usize = 65_536;
pub const ENCODED_HEADER_BYTES: usize = 10;
pub const MAX_ENCODED_BYTES: usize = ENCODED_HEADER_BYTES + MAX_PLAINTEXT_BYTES;

/// A trusted caller's per-write choice. Compression exposes length changes:
/// do not combine secrets and attacker-controlled data in one compressed record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    Disabled,
    IfSmaller,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectionError {
    InvalidInput,
    KeyOwnerBound,
    WrongKeyOwner,
    Locked,
    WrongHost,
    StaleOperation,
    RecordMissing,
    RevisionConflict,
    RevisionExhausted,
    GenerationExhausted,
    KeyUnavailable,
    NonceExhausted,
    Integrity,
    Encryption,
    Encoding,
    InvalidEncoding,
    Authorization(HostError),
}

impl ProtectionError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidInput => "protection_invalid_input",
            Self::KeyOwnerBound => "protection_key_owner_bound",
            Self::WrongKeyOwner => "protection_wrong_key_owner",
            Self::Locked => "protection_locked",
            Self::WrongHost => "protection_wrong_host",
            Self::StaleOperation => "protection_stale_operation",
            Self::RecordMissing => "protection_record_missing",
            Self::RevisionConflict => "protection_revision_conflict",
            Self::RevisionExhausted => "protection_revision_exhausted",
            Self::GenerationExhausted => "protection_generation_exhausted",
            Self::KeyUnavailable => "protection_key_unavailable",
            Self::NonceExhausted => "protection_nonce_exhausted",
            Self::Integrity => "protection_integrity",
            Self::Encryption => "protection_encryption",
            Self::Encoding => "protection_encoding",
            Self::InvalidEncoding => "protection_invalid_encoding",
            Self::Authorization(error) => error.code(),
        }
    }
}

impl fmt::Display for ProtectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ProtectionError {}

impl From<HostError> for ProtectionError {
    fn from(error: HostError) -> Self {
        Self::Authorization(error)
    }
}

struct ProtectedRecord {
    nonce: [u8; 12],
    ciphertext: Vec<u8>,
}

struct Operation {
    store_identity: u64,
    epoch: u64,
    revision: u64,
    ticket: CallTicket,
}

struct CommittedRecord {
    revision: u64,
    protected: ProtectedRecord,
}

pub struct PendingWrite {
    operation: Operation,
    record: ProtectedRecord,
}

pub struct PendingRead {
    operation: Operation,
    plaintext: Zeroizing<Vec<u8>>,
}

/// Trusted owner of one ephemeral key and its lock gate, separate from records.
/// One owner can bind one RecordStore during its lifetime; dropping a RecordStore does not unbind it.
/// Locking retains the key and cannot recall already delivered plaintext.
pub struct KeyOwner {
    identity: u64,
    key: key::MemoryKey,
    bound: bool,
    unlocked: bool,
    epoch: u64,
}

/// Trusted owner of one plugin record, bound to a separately held key owner.
/// Use with one Host in a serialized control flow; no tenant identity is supplied.
pub struct RecordStore {
    identity: u64,
    host_identity: HostIdentity,
    key_owner_identity: u64,
    plugin: String,
    associated_data: Vec<u8>,
    current: Option<CommittedRecord>,
}
