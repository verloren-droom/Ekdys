//! Bounded JSON values shared by trusted host entry points and result validation.

use serde::{Deserialize, de, de::DeserializeSeed};
use serde_json::{Map, Number, Value, map::Entry};
use std::{borrow::Cow, collections::BTreeSet, fmt};
use zeroize::Zeroize;

mod object;
pub use object::{JsonObject, deserialize_objects};

pub const MAX_JSON_BYTES: usize = 65_536;
pub const MAX_JSON_DEPTH: usize = 32;
pub const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonError;

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid or unsupported JSON")
    }
}
impl std::error::Error for JsonError {}

/// Bounded JSON shared by the host and result validation. Containers add one level.
pub fn parse_json(text: &str) -> Result<Value, JsonError> {
    decode::<true>(text)
}

/// Apply exactly the same bounds and grammar without retaining a value tree.
/// Only keys of currently open objects are retained for duplicate detection.
/// Use this when the caller needs to validate text, not inspect its contents.
pub fn validate_json(text: &str) -> Result<(), JsonError> {
    decode::<false>(text).map(|_| ())
}

fn decode<const BUILD: bool>(text: &str) -> Result<Value, JsonError> {
    if text.len() > MAX_JSON_BYTES {
        return Err(JsonError);
    }
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let value = JsonValue::<BUILD> { depth: 0 }
        .deserialize(&mut deserializer)
        .map_err(|_| JsonError)?;
    deserializer.end().map_err(|_| JsonError)?;
    Ok(value)
}

// Both modes traverse every value with serde_json's syntax/Unicode decoder.
// BUILD=false drops each subtree as Null and retains only active object keys;
// it must still visit all entries to reject duplicates, depth and bad numbers.
struct JsonValue<const BUILD: bool> {
    depth: usize,
}

impl<'de, const BUILD: bool> DeserializeSeed<'de> for JsonValue<BUILD> {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de, const BUILD: bool> de::Visitor<'de> for JsonValue<BUILD> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded JSON without duplicate keys")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(if BUILD {
            Value::Bool(value)
        } else {
            Value::Null
        })
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        if value.unsigned_abs() > MAX_SAFE_INTEGER {
            return Err(E::custom("unsafe integer"));
        }
        Ok(if BUILD {
            Value::Number(value.into())
        } else {
            Value::Null
        })
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        if value > MAX_SAFE_INTEGER {
            return Err(E::custom("unsafe integer"));
        }
        Ok(if BUILD {
            Value::Number(value.into())
        } else {
            Value::Null
        })
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        if value.fract() == 0.0 && value.abs() > MAX_SAFE_INTEGER as f64 {
            return Err(E::custom("unsafe integer"));
        }
        Number::from_f64(value)
            .map(|number| {
                if BUILD {
                    Value::Number(number)
                } else {
                    Value::Null
                }
            })
            .ok_or_else(|| E::custom("nonfinite number"))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(if BUILD {
            Value::String(value.to_owned())
        } else {
            Value::Null
        })
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, mut sequence: A) -> Result<Value, A::Error> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(de::Error::custom("JSON depth exceeded"));
        }
        let mut values = Vec::new();
        while let Some(value) = sequence.next_element_seed(JsonValue::<BUILD> {
            depth: self.depth + 1,
        })? {
            if BUILD {
                values.push(value);
            }
        }
        Ok(if BUILD {
            Value::Array(values)
        } else {
            Value::Null
        })
    }

    fn visit_map<A: de::MapAccess<'de>>(self, mut object: A) -> Result<Value, A::Error> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(de::Error::custom("JSON depth exceeded"));
        }
        if !BUILD {
            let mut keys = BTreeSet::new();
            while let Some(key) = object.next_key::<Key<'de>>()? {
                // Compare decoded text, including borrowed/escaped duplicates,
                // before reading the value. No placeholder Value is retained.
                if !keys.insert(key) {
                    return Err(de::Error::custom("duplicate JSON key"));
                }
                object.next_value_seed(JsonValue::<false> {
                    depth: self.depth + 1,
                })?;
            }
            return Ok(Value::Null);
        }
        let mut values = Map::new();
        while let Some(key) = object.next_key::<String>()? {
            // Retain the vacant slot across value decoding: duplicate rejection
            // still precedes the value, and insertion needs no second lookup.
            let Entry::Vacant(entry) = values.entry(key) else {
                return Err(de::Error::custom("duplicate JSON key"));
            };
            let value = object.next_value_seed(JsonValue::<BUILD> {
                depth: self.depth + 1,
            })?;
            entry.insert(value);
        }
        Ok(Value::Object(values))
    }
}

// The validation index cannot outlive the input. Cow compares decoded text,
// regardless of representation; only escaped keys need a new owned allocation.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Key<'a>(Cow<'a, str>);

impl Drop for Key<'_> {
    fn drop(&mut self) {
        if let Cow::Owned(text) = &mut self.0 {
            text.zeroize();
        }
    }
}

impl<'de> Deserialize<'de> for Key<'de> {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;

        impl<'de> de::Visitor<'de> for KeyVisitor {
            type Value = Key<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object key")
            }

            fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
                Ok(Key(Cow::Borrowed(value)))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(Key(Cow::Owned(value.to_owned())))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(Key(Cow::Owned(value)))
            }
        }

        deserializer.deserialize_str(KeyVisitor)
    }
}
