//! Decode one bounded plugin selection without a temporary JSON value tree.
//! This grants nothing: the actor and Store still own all execution checks.

use super::super::protocol::{one, record_revision};
use ekdys_core::JsonObject;
use serde::{Deserialize, de};
use zeroize::Zeroizing;

const INVALID: &str = "invalid_storage_action";
const MAX_ACTION_BYTES: usize = 16_384;

pub(in super::super) enum StorageAction {
    Read {
        record: String,
    },
    Transform {
        record: String,
        guards: Vec<String>,
        file_transfer_policy: bool,
    },
    ReadRange {
        record: String,
        range: ekdys_storage::ReadRange,
    },
    Write {
        record: String,
        expected: Option<u64>,
        value: Zeroizing<String>,
    },
    WriteUpload {
        record: String,
        expected: Option<u64>,
        total_bytes: usize,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Read,
    Transform,
    ReadRange,
    Write,
    WriteUpload,
}

// Use a single closed object rather than an internally tagged enum, whose
// intermediate content buffer would retain the very copies we want to avoid.
// Each optional field rejects explicit null except expected, where missing
// and the required explicit null must remain distinct. Serde rejects duplicates
// (including escaped field names) before replacing an earlier protected value.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireAction {
    #[serde(deserialize_with = "one")]
    data_version: u8,
    operation: Operation,
    #[serde(default)]
    file_transfer_policy: bool,
    record: String,
    #[serde(default, deserialize_with = "guards")]
    guards: Vec<String>,
    #[serde(default, deserialize_with = "expected")]
    expected: Option<Option<u64>>,
    #[serde(default, deserialize_with = "value")]
    value: Option<Zeroizing<String>>,
    #[serde(default, deserialize_with = "number")]
    offset: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    length: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    total_bytes: Option<f64>,
}

fn guards<'de, D: de::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let keys = Vec::deserialize(d)?;
    if !(1..=4).contains(&keys.len()) {
        return Err(de::Error::custom(INVALID));
    }
    Ok(keys)
}

fn expected<'de, D: de::Deserializer<'de>>(d: D) -> Result<Option<Option<u64>>, D::Error> {
    let value = Option::<String>::deserialize(d)?;
    value
        .map(|text| record_revision(&text).ok_or_else(|| de::Error::custom(INVALID)))
        .transpose()
        .map(Some)
}

fn value<'de, D: de::Deserializer<'de>>(d: D) -> Result<Option<Zeroizing<String>>, D::Error> {
    bounded::<D, { super::MAX_DATA_BYTES }>(d).map(Some)
}

pub(super) fn bounded<'de, D: de::Deserializer<'de>, const LIMIT: usize>(
    d: D,
) -> Result<Zeroizing<String>, D::Error> {
    let text = Zeroizing::new(String::deserialize(d)?);
    if text.len() > LIMIT {
        return Err(de::Error::custom(INVALID));
    }
    Ok(text)
}

fn number<'de, D: de::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    f64::deserialize(d).map(Some)
}

fn integer(value: f64, maximum: usize) -> Result<usize, &'static str> {
    if value.is_finite() && value.fract() == 0.0 && (0.0..=maximum as f64).contains(&value) {
        Ok(value as usize)
    } else {
        Err(INVALID)
    }
}

impl StorageAction {
    pub(in super::super) fn parse(raw: &str) -> Result<Self, &'static str> {
        if raw.len() > MAX_ACTION_BYTES {
            return Err(INVALID);
        }
        let JsonObject(wire): JsonObject<WireAction> =
            serde_json::from_str(raw).map_err(|_| INVALID)?;
        if wire.file_transfer_policy && !matches!(wire.operation, Operation::Transform)
            || wire.data_version != 1
            || !ekdys_storage::valid_identifier(&wire.record)
            || wire.guards.iter().enumerate().any(|(index, guard)| {
                !matches!(wire.operation, Operation::Transform)
                    || guard == &wire.record
                    || !ekdys_storage::valid_identifier(guard)
                    || wire.guards[..index].contains(guard)
            })
        {
            return Err(INVALID);
        }
        match (
            wire.operation,
            wire.expected,
            wire.value,
            wire.offset,
            wire.length,
            wire.total_bytes,
        ) {
            (Operation::Read, None, None, None, None, None) => Ok(Self::Read {
                record: wire.record,
            }),
            (Operation::Transform, None, None, None, None, None) => Ok(Self::Transform {
                record: wire.record,
                guards: wire.guards,
                file_transfer_policy: wire.file_transfer_policy,
            }),
            (Operation::ReadRange, Some(expected), None, Some(offset), Some(length), None) => {
                let range = ekdys_storage::ReadRange::new(
                    expected,
                    integer(offset, ekdys_storage::MAX_RECORD_BYTES)?,
                    integer(length, ekdys_storage::MAX_READ_RANGE_BYTES)?,
                )
                .map_err(|_| INVALID)?;
                Ok(Self::ReadRange {
                    record: wire.record,
                    range,
                })
            }
            (Operation::Write, Some(expected), Some(value), None, None, None) => Ok(Self::Write {
                record: wire.record,
                expected,
                value,
            }),
            (Operation::WriteUpload, Some(expected), None, None, None, Some(total_bytes)) => {
                Ok(Self::WriteUpload {
                    record: wire.record,
                    expected,
                    total_bytes: integer(total_bytes, ekdys_storage::MAX_RECORD_BYTES)?,
                })
            }
            _ => Err(INVALID),
        }
    }
}
