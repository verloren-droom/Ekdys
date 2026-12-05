//! Immutable JSON text validated under the core grammar and budgets.
//!
//! These values only carry an in-process format invariant. Receiving bytes from
//! a worker, network or file still requires independent validation and authority.

use crate::{JsonError, validate_json};
use serde::{Serialize, Serializer};
use std::{fmt, ops::Deref};
use zeroize::Zeroizing;

/// A validated immutable borrow. Its lifetime prevents changes to the text.
///
/// ```compile_fail
/// let mut text = String::from("null");
/// let checked = ekdys_core::JsonTextRef::new(&text).unwrap();
/// text.push_str(" false");
/// let _ = checked.as_str();
/// ```
#[derive(Clone, Copy)]
pub struct JsonTextRef<'a>(&'a str);

impl<'a> JsonTextRef<'a> {
    pub fn new(text: &'a str) -> Result<Self, JsonError> {
        validate_json(text)?;
        Ok(Self(text))
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }

    /// Copy the same immutable bytes without repeating the grammar traversal.
    pub fn to_owned(self) -> JsonText {
        JsonText(Zeroizing::new(self.0.to_owned()))
    }
}

/// One owned validated text, cleared on rejection, ordinary drop or unwinding.
/// No mutable access or unchecked/deserialize constructor is provided.
///
/// ```compile_fail
/// let mut text = ekdys_core::JsonText::new(String::from("null")).unwrap();
/// text.push_str(" false");
/// ```
pub struct JsonText(Zeroizing<String>);

impl JsonText {
    /// Take ownership before validation so rejected text is also cleared.
    pub fn new(text: String) -> Result<Self, JsonError> {
        let text = Zeroizing::new(text);
        validate_json(&text)?;
        Ok(Self(text))
    }

    pub fn as_validated(&self) -> JsonTextRef<'_> {
        JsonTextRef(&self.0)
    }

    /// Transfer cleanup responsibility to the receiving owner without copying.
    pub fn into_string(mut self) -> String {
        std::mem::take(&mut *self.0)
    }
}

impl Deref for JsonText {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl Serialize for JsonText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self)
    }
}

impl fmt::Debug for JsonTextRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonTextRef")
            .field("bytes", &self.0.len())
            .finish()
    }
}

impl fmt::Debug for JsonText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonText")
            .field("bytes", &self.0.len())
            .finish()
    }
}
