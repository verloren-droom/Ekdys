use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const PLUGIN_RESOURCES_FILE: &str = "resources.bin";
pub const MAX_PLUGIN_RESOURCES: usize = 32;
pub const MAX_PLUGIN_RESOURCE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_PLUGIN_RESOURCES_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginResource {
    pub name: String,
    pub bytes: usize,
    pub sha256: String,
}

#[derive(Clone, Copy)]
pub struct PluginProgram<'a> {
    pub entry: super::PluginEntry,
    pub source: &'a str,
    pub resources: &'a [PluginResource],
    pub resource_bytes: &'a [u8],
}

impl<'a> From<&'a str> for PluginProgram<'a> {
    fn from(source: &'a str) -> Self {
        Self {
            entry: super::PluginEntry::JavaScript,
            source,
            resources: &[],
            resource_bytes: &[],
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
    if resources.len() > MAX_PLUGIN_RESOURCES {
        return None;
    }
    let mut names = HashSet::new();
    let mut total = 0;
    for resource in resources {
        if !valid_plugin_resource_name(&resource.name)
            || !names.insert(resource.name.as_str())
            || !(1..=MAX_PLUGIN_RESOURCE_BYTES).contains(&resource.bytes)
            || crate::encoding::parse_hex::<32>(&resource.sha256).is_none()
        {
            return None;
        }
        total += resource.bytes;
    }
    (total <= MAX_PLUGIN_RESOURCES_BYTES).then_some(total)
}
