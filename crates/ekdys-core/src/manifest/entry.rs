use serde::{Deserialize, Serialize};

/// A fixed package entry identifies the source language. The worker chooses its implementation.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(try_from = "String")]
pub enum PluginEntry {
    #[default]
    JavaScript,
    Lua,
}

impl PluginEntry {
    pub const fn filename(self) -> &'static str {
        match self {
            Self::JavaScript => "plugin.js",
            Self::Lua => "plugin.lua",
        }
    }

    pub fn from_filename(name: &str) -> Option<Self> {
        [Self::JavaScript, Self::Lua]
            .into_iter()
            .find(|entry| entry.filename() == name)
    }
}

impl Serialize for PluginEntry {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.filename())
    }
}

impl TryFrom<String> for PluginEntry {
    type Error = &'static str;
    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::from_filename(&name).ok_or("invalid plugin entry")
    }
}
