//! One logical address space across numbered packs. Admission verifies every
//! byte. An installed runtime holds only the authenticated root index page and
//! opens the files touched by a request, even for a resource spanning packs.

mod index;
use crate::{
    Payload,
    files::Directory,
    payload::{CHUNK, Writer},
};
use ekdys_core::{
    Manifest, PluginResource, ResourceReader, encoding::parse_hex, plugin_resource_bytes,
};
use ring::digest::{Context, SHA256, digest};
use std::io::Read;
#[cfg(any(unix, windows))]
use std::path::{Path, PathBuf};

pub const RESOURCE_INDEX: &str = "resources.idx";
const HASH: usize = 32;
const MISMATCH: &str = "package_resource_mismatch";
const INVALID: &str = "package_resources_invalid";
const MISSING: &str = "package_resources_missing";

#[derive(Clone, Copy)]
pub struct Layout {
    total: usize,
    pack: usize,
}

impl Layout {
    pub fn for_manifest(manifest: &Manifest) -> Result<Self, &'static str> {
        let total = plugin_resource_bytes(&manifest.resources).ok_or("invalid_manifest")?;
        let pack = manifest.resource_packs.as_ref().map_or(CHUNK, |p| p.bytes);
        if pack == 0
            || !pack.is_multiple_of(CHUNK)
            || (total != 0) != manifest.resource_packs.is_some()
        {
            return Err("invalid_manifest");
        }
        Ok(Self { total, pack })
    }

    pub fn total(self) -> usize {
        self.total
    }

    pub fn pack_count(self) -> usize {
        self.total.div_ceil(self.pack)
    }

    pub fn packs(self) -> impl Iterator<Item = Pack> {
        (0..self.total)
            .step_by(self.pack)
            .map(move |offset| self.at(offset))
    }

    fn at(self, offset: usize) -> Pack {
        let number = offset / self.pack;
        let offset = number * self.pack;
        Pack {
            name: format!("resources-{number}.bin"),
            offset,
            bytes: self.pack.min(self.total - offset),
        }
    }
}

pub struct Pack {
    pub name: String,
    pub offset: usize,
    pub bytes: usize,
}

pub(crate) fn is_pack(name: &str) -> bool {
    name.strip_prefix("resources-")
        .and_then(|s| s.strip_suffix(".bin"))
        .is_some_and(|n| {
            !n.is_empty()
                && (n == "0" || !n.starts_with('0'))
                && n.bytes().all(|b| b.is_ascii_digit())
        })
}

/// A single forward-only receiver for directories, HTTPS, archives and IPC.
/// Part names are derived from a checked manifest and never become input paths.
pub struct ResourceWriter<'a> {
    layout: Layout,
    data: Writer,
    index: Writer,
    expected_index: Option<[u8; HASH]>,
    entries: &'a [PluginResource],
    entry_digest: Context,
    entry_offset: usize,
    check: &'a dyn Fn() -> Result<(), &'static str>,
}

impl<'a> ResourceWriter<'a> {
    pub(crate) fn new(
        manifest: &'a Manifest,
        check: &'a dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        let layout = Layout::for_manifest(manifest)?;
        let expected_index = manifest
            .resource_packs
            .as_ref()
            .and_then(|packs| parse_hex(&packs.index_sha256));
        Ok(Self {
            layout,
            data: Writer::new(layout.total, layout.index_disk_bytes())?,
            index: Writer::new(layout.leaves(), 0)?,
            expected_index,
            entries: &manifest.resources,
            entry_digest: Context::new(&SHA256),
            entry_offset: 0,
            check,
        })
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn receive(
        &mut self,
        name: &str,
        size: usize,
        mut fill: impl FnMut(&mut [u8]) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if self.data.remaining() == 0 {
            return Err(INVALID);
        }
        let expected = self.layout.at(self.layout.total - self.data.remaining());
        if name != expected.name || size != expected.bytes {
            return Err(INVALID);
        }
        let mut block = vec![0; CHUNK.min(size)];
        let mut remaining = size;
        while remaining != 0 {
            (self.check)()?;
            let bytes = &mut block[..remaining.min(CHUNK)];
            fill(bytes)?;
            self.consume(bytes)?;
            let hash = digest(&SHA256, bytes);
            self.index.push(hash.as_ref())?;
            self.data.push(bytes)?;
            remaining -= bytes.len();
        }
        Ok(())
    }

    fn consume(&mut self, mut bytes: &[u8]) -> Result<(), &'static str> {
        while !bytes.is_empty() {
            let entry = self.entries.first().ok_or(INVALID)?;
            let count = bytes.len().min(entry.bytes - self.entry_offset);
            self.entry_digest.update(&bytes[..count]);
            self.entry_offset += count;
            bytes = &bytes[count..];
            if self.entry_offset == entry.bytes {
                let hash =
                    std::mem::replace(&mut self.entry_digest, Context::new(&SHA256)).finish();
                if hash.as_ref() != parse_hex::<HASH>(&entry.sha256).ok_or(INVALID)? {
                    return Err(MISMATCH);
                }
                self.entries = &self.entries[1..];
                self.entry_offset = 0;
            }
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<Resources, &'static str> {
        if !self.entries.is_empty() {
            return Err(MISSING);
        }
        let index = index::build(self.index.finish()?, self.expected_index, self.check)?;
        let bytes = self.data.finish()?;
        Ok(Resources {
            layout: self.layout,
            data: Data::Snapshot { bytes, index },
        })
    }

    pub(crate) fn directory(&mut self, directory: &Directory) -> Result<(), &'static str> {
        for part in self.layout.packs() {
            let mut file = directory.exact_file(&part.name, part.bytes)?;
            self.receive(&part.name, part.bytes, |chunk| {
                file.read_exact(chunk).map_err(|_| MISSING)
            })?;
            require_end(file)?;
        }
        Ok(())
    }
}

fn require_end(mut input: impl Read) -> Result<(), &'static str> {
    match input.read(&mut [0]) {
        Ok(0) => Ok(()),
        Ok(_) => Err(INVALID),
        Err(_) => Err("package_unreadable"),
    }
}

enum Data {
    Snapshot {
        bytes: Payload,
        index: Vec<Payload>,
    },
    #[cfg(any(unix, windows))]
    Installed(Installed),
}

#[cfg(any(unix, windows))]
struct Installed {
    path: PathBuf,
    directory: (u64, u64),
    index: index::Verified,
}

#[cfg(any(unix, windows))]
impl Installed {
    fn open(&self) -> Result<Directory, &'static str> {
        let directory = Directory::open_private(&self.path)?;
        if ekdys_private::files::file_identity(&directory.file).map_err(|_| MISSING)?
            != self.directory
        {
            return Err(MISMATCH);
        }
        Ok(directory)
    }

    fn read(&self, layout: Layout, offset: usize, output: &mut [u8]) -> Result<(), &'static str> {
        let end = offset + output.len();
        let directory = self.open()?;
        let mut index = self.index.reader(&directory)?;
        let mut cursor = offset;
        let mut block = vec![0; CHUNK.min(layout.total)];
        while cursor < end {
            let part = layout.at(cursor);
            let mut file = directory.exact_file(&part.name, part.bytes)?;
            while cursor < end.min(part.offset + part.bytes) {
                let number = cursor / CHUNK;
                let start = number * CHUNK;
                let bytes = &mut block[..CHUNK.min(layout.total - start)];
                crate::files::read_range(&mut file, (start - part.offset) as u64, bytes)
                    .map_err(|_| MISSING)?;
                index.verify(number, bytes)?;
                let next = end.min(start + bytes.len());
                output[cursor - offset..next - offset]
                    .copy_from_slice(&bytes[cursor - start..next - start]);
                cursor = next;
            }
        }
        Ok(())
    }
}

pub(crate) struct Resources {
    pub layout: Layout,
    data: Data,
}

impl Resources {
    pub fn len(&self) -> usize {
        self.layout.total
    }

    #[cfg(any(unix, windows))]
    pub fn visit_index(
        &self,
        mut emit: impl FnMut(&[u8]) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        match &self.data {
            Data::Snapshot { index, .. } => {
                for level in index {
                    level.visit(&mut emit)?;
                }
                Ok(())
            }
            Data::Installed(install) => install.index.visit(&install.open()?, emit),
        }
    }

    #[cfg(any(unix, windows))]
    pub fn installed(
        path: &Path,
        directory: &Directory,
        manifest: &Manifest,
    ) -> Result<Self, &'static str> {
        let layout = Layout::for_manifest(manifest)?;
        let data = if let Some(packs) = &manifest.resource_packs {
            let expected = parse_hex(&packs.index_sha256).ok_or(INVALID)?;
            Data::Installed(Installed {
                path: path.into(),
                directory: ekdys_private::files::file_identity(&directory.file)
                    .map_err(|_| MISSING)?,
                index: index::Verified::open(directory, layout, expected)?,
            })
        } else {
            Data::Snapshot {
                bytes: Payload::default(),
                index: Vec::new(),
            }
        };
        Ok(Self { layout, data })
    }

    /// An entire named item has its own authenticated digest in the manifest.
    /// Reading a small icon needs neither unrelated bytes nor the block index.
    #[cfg(any(unix, windows))]
    pub fn read_entry(
        directory: &Directory,
        manifest: &Manifest,
        offset: usize,
        entry: &PluginResource,
    ) -> Result<Vec<u8>, &'static str> {
        let layout = Layout::for_manifest(manifest)?;
        let mut output = vec![0; entry.bytes];
        let mut cursor = offset;
        let end = offset + entry.bytes;
        while cursor < end {
            let part = layout.at(cursor);
            let mut file = directory.exact_file(&part.name, part.bytes)?;
            let next = end.min(part.offset + part.bytes);
            crate::files::read_range(
                &mut file,
                (cursor - part.offset) as u64,
                &mut output[cursor - offset..next - offset],
            )
            .map_err(|_| MISSING)?;
            cursor = next;
        }
        if digest(&SHA256, &output).as_ref() != parse_hex::<HASH>(&entry.sha256).ok_or(INVALID)? {
            return Err(MISMATCH);
        }
        Ok(output)
    }
}

impl ResourceReader for Resources {
    fn read_exact_at(&self, offset: usize, output: &mut [u8]) -> Result<(), &'static str> {
        if offset > self.len() || output.len() > self.len() - offset {
            return Err(INVALID);
        }
        if output.is_empty() {
            return Ok(());
        }
        match &self.data {
            Data::Snapshot { bytes, .. } => bytes
                .read_exact_at(offset, output)
                .map_err(|_| "package_unreadable"),
            #[cfg(any(unix, windows))]
            Data::Installed(install) => install.read(self.layout, offset, output),
        }
    }
}
