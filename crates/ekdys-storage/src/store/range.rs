//! Bounded record slices and block restores share the original final authorization.
//! It owns no cursor, transaction, connection or network lifetime.

use super::{PendingRead, State, Store, verify_location};
use crate::{ReadRange, Record, RecordChunk, Result, valid_identifier};
use ekdys_core::{Capability, Host};
use ekdys_protection::{ENCODED_HEADER_BYTES, MAX_ENCODED_BYTES, codec};
use rusqlite::{OptionalExtension, params, types::ValueRef};
use zeroize::Zeroizing;

#[must_use = "finish the range read before delivering plaintext"]
pub struct PendingReadRange<'a> {
    pending: PendingRead<'a>,
    total_bytes: usize,
    offset: usize,
}

impl Store {
    /// Borrow one bounded authenticated SQL value, then copy only the raw slice
    /// or decode one compressed block. No state survives the request.
    /// A missing first range is distinct from a stale revision or continuation.
    pub fn begin_read_range(
        &mut self,
        host: &Host,
        record_id: &str,
        range: ReadRange,
    ) -> Result<PendingReadRange<'_>> {
        if !valid_identifier(record_id) {
            return Err("storage_invalid_input");
        }
        let ticket = self.begin(host, Capability::StorageRead)?;
        verify_location(&self.location, &mut self.state)?;
        // WITHOUT ROWID cursors materialize each payload reference separately.
        // Check metadata first, then borrow one bounded value for either encoding.
        let read = self
            .connection()?
            .prepare_cached(
                "SELECT revision,CASE WHEN typeof(value)='blob' AND length(value) BETWEEN ?2 AND ?3 THEN value ELSE NULL END FROM ekdys_records WHERE record_id=?1",
            )
            .and_then(|mut statement| {
                statement.query_row(
                    params![record_id, ENCODED_HEADER_BYTES as i64, MAX_ENCODED_BYTES as i64],
                    |row| {
                    let revision: i64 = row.get(0)?;
                    if revision < 1 || revision > self.usage.revision {
                        return Ok(Err("storage_record_failed"));
                    }
                    let encoded = match row.get_ref(1)? {
                        ValueRef::Blob(bytes)
                            if (ENCODED_HEADER_BYTES..=MAX_ENCODED_BYTES).contains(&bytes.len()) => bytes,
                        _ => return Ok(Err("storage_record_failed")),
                    };
                    let header = codec::parse_header(&encoded[..ENCODED_HEADER_BYTES], encoded.len());
                    let Ok(header) = header else { return Ok(Err("storage_record_failed")); };
                    let total = header.original_bytes();
                    if range.expected_revision.is_some_and(|expected| expected != revision as u64) {
                        return Ok(Err("storage_revision_conflict"));
                    }
                    if range.offset > total {
                        return Ok(Err("storage_invalid_input"));
                    }
                    let count = (total - range.offset).min(range.length);
                    let value = if header.is_compressed() {
                        let Ok(plaintext) = codec::decode_borrowed(encoded) else {
                            return Ok(Err("storage_record_failed"));
                        };
                        Zeroizing::new(plaintext[range.offset..range.offset + count].to_vec())
                    } else {
                        let start = ENCODED_HEADER_BYTES + range.offset;
                        Zeroizing::new(encoded[start..start + count].to_vec())
                    };
                    Ok(Ok((total, Record { revision: revision as u64, value })))
                    },
                )
            })
            .optional();
        let (total_bytes, record) = match read {
            Ok(Some(Ok((total, record)))) => (total, Some(record)),
            Ok(None) if range.expected_revision.is_none() && range.offset == 0 => (0, None),
            Ok(None) => return Err("storage_revision_conflict"),
            Ok(Some(Err(code))) if code != "storage_record_failed" => return Err(code),
            Ok(Some(Err(_))) | Err(_) => {
                self.state = State::Retired;
                return Err("storage_record_failed");
            }
        };
        Ok(PendingReadRange {
            pending: PendingRead {
                store: self,
                ticket,
                record_id: record_id.into(),
                record,
            },
            total_bytes,
            offset: range.offset,
        })
    }
}

impl PendingReadRange<'_> {
    pub fn finish(self, host: &Host) -> Result<Option<RecordChunk>> {
        let Self {
            pending,
            total_bytes,
            offset,
        } = self;
        pending.finish(host).map(|record| {
            record.map(|record| RecordChunk {
                revision: record.revision,
                total_bytes,
                offset,
                value: record.value,
            })
        })
    }
}
