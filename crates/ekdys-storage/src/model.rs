use crate::Result;
use zeroize::Zeroizing;

pub const MAX_RECORD_BYTES: usize = 65_536;
pub const MAX_READ_RANGE_BYTES: usize = 8_192;
const MAX_RECORDS: u32 = 4_096;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

/// Logical record and plaintext-byte budgets, not physical database quotas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub(crate) max_records: u32,
    pub(crate) max_bytes: u64,
}

impl Limits {
    pub fn new(max_records: u32, max_bytes: u64) -> Result<Self> {
        if max_records == 0
            || max_records > MAX_RECORDS
            || max_bytes == 0
            || max_bytes > MAX_TOTAL_BYTES
        {
            return Err("storage_invalid_limits");
        }
        Ok(Self {
            max_records,
            max_bytes,
        })
    }

    pub fn max_records(self) -> u32 {
        self.max_records
    }
    pub fn max_bytes(self) -> u64 {
        self.max_bytes
    }
}

/// Independent expected target and namespace supplied by the trusted owner.
#[derive(Clone, PartialEq, Eq)]
pub struct Context {
    pub(crate) store_id: [u8; 16],
    pub(crate) plugin: String,
    pub(crate) namespace: String,
    pub(crate) limits: Limits,
}

impl Context {
    pub fn new(store_id: [u8; 16], plugin: &str, namespace: &str, limits: Limits) -> Result<Self> {
        if store_id == [0; 16]
            || !ekdys_core::valid_plugin_id(plugin)
            || !valid_identifier(namespace)
        {
            return Err("storage_invalid_context");
        }
        Ok(Self {
            store_id,
            plugin: plugin.into(),
            namespace: namespace.into(),
            limits,
        })
    }

    pub fn store_id(&self) -> &[u8; 16] {
        &self.store_id
    }
    pub fn plugin(&self) -> &str {
        &self.plugin
    }
    pub fn namespace(&self) -> &str {
        &self.namespace
    }
    pub fn limits(&self) -> Limits {
        self.limits
    }
}

/// Plaintext is released only by a successful final authorization check.
pub struct Record {
    pub revision: u64,
    pub value: Zeroizing<Vec<u8>>,
}

/// A bounded byte range; later ranges must name the first range's revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadRange {
    pub(crate) expected_revision: Option<u64>,
    pub(crate) offset: usize,
    pub(crate) length: usize,
}

impl ReadRange {
    pub fn new(expected_revision: Option<u64>, offset: usize, length: usize) -> Result<Self> {
        if expected_revision.is_some_and(|revision| revision == 0 || revision > i64::MAX as u64)
            || offset > MAX_RECORD_BYTES
            || length == 0
            || length > MAX_READ_RANGE_BYTES
            || (offset > 0 && expected_revision.is_none())
        {
            return Err("storage_invalid_input");
        }
        Ok(Self {
            expected_revision,
            offset,
            length,
        })
    }
}

/// One final-authorized slice of a fixed record revision, without a live cursor.
pub struct RecordChunk {
    pub revision: u64,
    pub total_bytes: usize,
    pub offset: usize,
    pub value: Zeroizing<Vec<u8>>,
}

/// Shared namespace and record syntax; validity does not grant data access.
pub fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.:-".contains(&byte)
        })
}

/// Persisted rows also include event keys created only by the typed event API.
/// Public namespaces and record operations retain their narrower syntax.
pub(crate) fn valid_stored_identifier(value: &str) -> bool {
    valid_identifier(value)
        || (value.len() == 65
            && value.starts_with('!')
            && value.as_bytes()[1..]
                .iter()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte)))
}
