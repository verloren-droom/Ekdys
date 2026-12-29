//! SHA-256 pages are stored from leaves to root. A running package keeps the
//! authenticated root only. Lower pages are verified on their path to a block.
use super::{HASH, Layout, MISMATCH, MISSING, RESOURCE_INDEX};
use crate::{
    Payload,
    files::{Directory, read_range},
    payload::{CHUNK, Writer},
};
use ring::digest::{SHA256, digest};
use std::fs::File;

const PAGE: usize = 4096;
const FANOUT: usize = PAGE / HASH;
type Hash = [u8; HASH];

impl Layout {
    pub(super) fn leaves(self) -> usize {
        self.total.div_ceil(CHUNK) * HASH
    }

    fn levels(self) -> impl Iterator<Item = usize> {
        std::iter::successors((self.total != 0).then(|| self.leaves()), |&size| {
            (size > PAGE).then(|| size.div_ceil(PAGE) * HASH)
        })
    }

    pub fn index_bytes(self) -> usize {
        self.levels().sum()
    }

    pub(super) fn index_disk_bytes(self) -> usize {
        self.levels().filter(|&size| size > CHUNK).sum()
    }
}

pub(super) fn build(
    leaves: Payload,
    expected: Option<Hash>,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<Vec<Payload>, &'static str> {
    let Some(expected) = expected else {
        return Ok(Vec::new());
    };
    let mut layers = vec![leaves];
    loop {
        let current = layers.last().expect("leaf layer");
        if current.len() <= PAGE {
            current.visit(|root| verify(root, expected))?;
            return Ok(layers);
        }
        let mut parent = Writer::new(current.len().div_ceil(PAGE) * HASH, 0)?;
        // Payload visits full 64 KiB chunks except at the end of the layer.
        const { assert!(CHUNK.is_multiple_of(PAGE)) };
        current.visit(|chunk| {
            check()?;
            for page in chunk.chunks(PAGE) {
                parent.push(digest(&SHA256, page).as_ref())?;
            }
            Ok(())
        })?;
        layers.push(parent.finish()?);
    }
}

fn verify(data: &[u8], expected: Hash) -> Result<(), &'static str> {
    if digest(&SHA256, data).as_ref() != expected {
        return Err(MISMATCH);
    }
    Ok(())
}

fn entry(page: &[u8], number: usize) -> Result<Hash, &'static str> {
    let start = number % FANOUT * HASH;
    page.get(start..start + HASH)
        .ok_or(MISSING)?
        .try_into()
        .map_err(|_| MISSING)
}

struct Layer {
    start: usize,
    size: usize,
}

pub(super) struct Verified {
    layers: Vec<Layer>,
    root: Vec<u8>,
    bytes: usize,
}

impl Verified {
    pub(super) fn open(
        directory: &Directory,
        layout: Layout,
        expected: Hash,
    ) -> Result<Self, &'static str> {
        let bytes = layout.index_bytes();
        let mut file = directory.exact_file(RESOURCE_INDEX, bytes)?;
        let mut layers = Vec::new();
        let mut start = 0;
        for size in layout.levels().take_while(|&size| size > PAGE) {
            layers.push(Layer { start, size });
            start += size;
        }
        let mut root = vec![0; bytes - start];
        read_range(&mut file, start as u64, &mut root).map_err(|_| MISSING)?;
        verify(&root, expected)?;
        Ok(Self {
            layers,
            root,
            bytes,
        })
    }

    /// Reuse one scratch page along the entire verified path.
    fn page(
        &self,
        file: &mut File,
        level: usize,
        number: usize,
        output: &mut [u8],
    ) -> Result<usize, &'static str> {
        let expected = if level + 1 == self.layers.len() {
            entry(&self.root, number)?
        } else {
            let size = self.page(file, level + 1, number / FANOUT, output)?;
            entry(&output[..size], number)?
        };
        let layer = &self.layers[level];
        let offset = number * PAGE;
        let size = PAGE.min(layer.size.checked_sub(offset).ok_or(MISSING)?);
        read_range(file, (layer.start + offset) as u64, &mut output[..size])
            .map_err(|_| MISSING)?;
        verify(&output[..size], expected)?;
        Ok(size)
    }

    pub(super) fn reader(&self, directory: &Directory) -> Result<Reader<'_>, &'static str> {
        let lower = if self.layers.is_empty() {
            None
        } else {
            Some(directory.exact_file(RESOURCE_INDEX, self.bytes)?)
        };
        Ok(Reader {
            index: self,
            lower,
            page: None,
            scratch: Vec::new(),
        })
    }

    pub(super) fn visit(
        &self,
        directory: &Directory,
        mut emit: impl FnMut(&[u8]) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if !self.layers.is_empty() {
            let mut file = directory.exact_file(RESOURCE_INDEX, self.bytes)?;
            let mut scratch = vec![0; PAGE];
            for (level, layer) in self.layers.iter().enumerate() {
                for number in 0..layer.size.div_ceil(PAGE) {
                    let size = self.page(&mut file, level, number, &mut scratch)?;
                    emit(&scratch[..size])?;
                }
            }
        }
        emit(&self.root)
    }
}

pub(super) struct Reader<'a> {
    index: &'a Verified,
    lower: Option<File>,
    page: Option<usize>,
    scratch: Vec<u8>,
}

impl Reader<'_> {
    pub(super) fn verify(&mut self, block: usize, data: &[u8]) -> Result<(), &'static str> {
        let Some(file) = &mut self.lower else {
            return verify(data, entry(&self.index.root, block)?);
        };
        let page = block / FANOUT;
        if self.page != Some(page) {
            // Verification may fail after overwriting the previous page.
            self.page = None;
            self.scratch.resize(PAGE, 0);
            let size = self.index.page(file, 0, page, &mut self.scratch)?;
            self.scratch.truncate(size);
            self.page = Some(page);
        }
        verify(data, entry(&self.scratch, block)?)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::tests::TestPackage;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn three_levels_authenticate_only_the_pages_needed_for_a_sparse_read() {
        // A logical GiB and a tail page require only half a MiB of test hashes.
        let blocks = FANOUT * FANOUT + 1;
        let layout = Layout {
            total: (blocks - 1) * CHUNK + 3,
            pack: CHUNK,
        };
        let page_hash = digest(&SHA256, b"abc");
        let leaves = page_hash.as_ref().repeat(blocks);
        let mut parents = Vec::new();
        for page in leaves.chunks(PAGE) {
            parents.extend_from_slice(digest(&SHA256, page).as_ref());
        }
        let mut root = Vec::new();
        for page in parents.chunks(PAGE) {
            root.extend_from_slice(digest(&SHA256, page).as_ref());
        }
        let expected: Hash = digest(&SHA256, &root).as_ref().try_into().unwrap();
        let mut input = leaves.as_slice();
        let payload = Payload::from_reader(&mut input, leaves.len(), &|| Ok(())).unwrap();
        let levels = build(payload, Some(expected), &|| Ok(())).unwrap();
        assert_eq!(levels.len(), 3);
        let mut raw = Vec::new();
        for level in levels {
            level
                .visit(|chunk| {
                    raw.extend_from_slice(chunk);
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(raw.len(), layout.index_bytes());
        assert_eq!(
            raw,
            [leaves.as_slice(), parents.as_slice(), root.as_slice()].concat()
        );
        let fixture = TestPackage::new();
        fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o700)).unwrap();
        let path = fixture.0.join(RESOURCE_INDEX);
        let directory = Directory::open_private(&fixture.0).unwrap();
        for offset in [0, leaves.len()] {
            raw[offset] ^= 1;
            fs::write(&path, &raw).unwrap();
            let index = Verified::open(&directory, layout, expected).unwrap();
            assert!(index.root.len() <= PAGE);
            let mut read = index.reader(&directory).unwrap();
            assert_eq!(read.verify(blocks - 1, b"abc"), Ok(()));
            assert_eq!(read.verify(0, b"abc"), Err(MISMATCH));
            assert_eq!(read.verify(blocks - 1, b"abc"), Ok(()));
            raw[offset] ^= 1;
        }
        *raw.last_mut().unwrap() ^= 1;
        fs::write(&path, raw).unwrap();
        assert_eq!(
            Verified::open(&directory, layout, expected).err(),
            Some(MISMATCH)
        );
    }
}
