use ekdys_core::PluginResource;
use std::{collections::BTreeMap, ops::Range};

#[derive(Default)]
pub struct ResourceBundle {
    index: BTreeMap<String, Range<usize>>,
    bytes: Vec<u8>,
}

impl ResourceBundle {
    pub fn new(resources: Vec<PluginResource>, bytes: Vec<u8>) -> Option<Self> {
        if ekdys_core::plugin_resource_bytes(&resources) != Some(bytes.len()) {
            return None;
        }
        let mut offset = 0;
        let index = resources
            .into_iter()
            .map(|resource| {
                let start = offset;
                offset += resource.bytes;
                (resource.name, start..offset)
            })
            .collect();
        Some(Self { index, bytes })
    }

    pub fn get(&self, name: &str) -> Option<&[u8]> {
        Some(&self.bytes[self.index.get(name)?.clone()])
    }
}
