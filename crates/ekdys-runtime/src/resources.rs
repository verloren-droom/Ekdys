use ekdys_core::PluginResource;
use std::collections::BTreeMap;

type ReadRange = fn(usize, usize, &mut [u8]) -> Result<(), &'static str>;

pub struct ResourceBundle {
    index: BTreeMap<String, (usize, usize)>,
    read: ReadRange,
    memory_budget: usize,
}

impl ResourceBundle {
    pub fn new(resources: Vec<PluginResource>, memory_budget: usize, read: ReadRange) -> Self {
        let index = resources
            .into_iter()
            .enumerate()
            .map(|(index, item)| (item.name, (index, item.bytes)))
            .collect();
        Self {
            index,
            read,
            memory_budget,
        }
    }

    pub fn size(&self, name: &str) -> Option<usize> {
        self.index.get(name).map(|entry| entry.1)
    }

    pub fn load(
        &self,
        name: &str,
        offset: usize,
        length: Option<usize>,
    ) -> Result<Option<Vec<u8>>, &'static str> {
        let Some(&(index, size)) = self.index.get(name) else {
            return Ok(None);
        };
        const INVALID: &str = "Resource range is outside the file or VM budget";
        let remaining = size.checked_sub(offset).ok_or(INVALID)?;
        let length = length.unwrap_or(remaining);
        if length > remaining || length > self.memory_budget {
            return Err(INVALID);
        }
        let mut data = Vec::new();
        data.try_reserve_exact(length)
            .map_err(|_| "Resource memory unavailable")?;
        data.resize(length, 0);
        (self.read)(index, offset, &mut data)?;
        Ok(Some(data))
    }
}
