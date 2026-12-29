use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Pack boundaries align with authenticated blocks, even for a resource
/// spanning several files. The final block uses its actual length.
pub const RESOURCE_BLOCK_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourcePacks {
    pub bytes: usize,
    pub index_sha256: String,
}

impl ResourcePacks {
    pub(super) fn valid(&self) -> bool {
        self.bytes != 0
            && self.bytes.is_multiple_of(RESOURCE_BLOCK_BYTES)
            && self.bytes as u64 <= crate::MAX_SAFE_INTEGER
            && crate::encoding::parse_hex::<32>(&self.index_sha256).is_some()
    }
}

/// The host lends only an immutable range reader to the executor. The worker
/// cannot select another package, supply a path, or inherit a storage handle.
pub trait ResourceReader: Sync {
    /// Failures are stable host codes and never contain paths or data.
    fn read_exact_at(&self, offset: usize, output: &mut [u8]) -> Result<(), &'static str>;
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginResource {
    pub name: String,
    pub bytes: usize,
    pub sha256: String,
}

#[derive(Clone, Copy)]
pub struct PluginProgram<'a> {
    pub main: super::PluginEntry,
    pub source: &'a str,
    pub resources: &'a [PluginResource],
    pub reader: Option<&'a dyn ResourceReader>,
}

impl<'a> From<&'a str> for PluginProgram<'a> {
    fn from(source: &'a str) -> Self {
        Self {
            main: super::PluginEntry::JavaScript,
            source,
            resources: &[],
            reader: None,
        }
    }
}

impl<'a> From<&'a String> for PluginProgram<'a> {
    fn from(source: &'a String) -> Self {
        source.as_str().into()
    }
}

/// Resource names identify entries in the bundle. They never become paths.
pub fn valid_plugin_resource_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_lowercase()
        && !name.ends_with('.')
        && !name.contains("..")
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-' | b'_')
        })
}

pub fn plugin_resource_bytes(resources: &[PluginResource]) -> Option<usize> {
    let mut names = HashSet::new();
    let mut total = 0usize;
    for resource in resources {
        if !valid_plugin_resource_name(&resource.name)
            || !names.insert(resource.name.as_str())
            || resource.bytes == 0
            || crate::encoding::parse_hex::<32>(&resource.sha256).is_none()
        {
            return None;
        }
        total = total.checked_add(resource.bytes)?;
    }
    (total as u64 <= crate::MAX_SAFE_INTEGER).then_some(total)
}
