//! Publish admitted public bytes into a new directory, never replace an install.

use crate::{
    INSTALL_RECEIPT_FILE, Package, RESOURCE_INDEX, files::Directory, payload::CHUNK,
    resources::Layout, source::Origin,
};
use ekdys_core::{PluginEntry, ResourceReader, encoding::encode_hex};
use std::{fs::File, io::Write, path::Path};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

mod ownership;
pub use ownership::Installation;
use ownership::{Created, Tracking};

const PENDING_MANIFEST: &str = "plugin.pending";
#[cfg(unix)]
use unix::{publish, remove_member};
#[cfg(windows)]
use windows::{publish, remove_member};

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    sha256: String,
    origin: Origin,
}

impl Origin {
    pub fn read_installed(path: &Path, digest: &str) -> Result<Self, &'static str> {
        Self::read_receipt(&Directory::open(path)?, digest)
    }

    pub(super) fn read_receipt(directory: &Directory, digest: &str) -> Result<Self, &'static str> {
        directory.require_private()?;
        let (file, metadata) = directory.open_regular(INSTALL_RECEIPT_FILE, 4096)?;
        #[cfg(unix)]
        let private_receipt = {
            use std::os::unix::fs::MetadataExt;
            metadata.uid() == nix::unistd::geteuid().as_raw()
                && metadata.nlink() == 1
                && metadata.mode() & 0o077 == 0
        };
        #[cfg(windows)]
        let private_receipt = ekdys_private::files::has_private_access(&file)
            && ekdys_private::files::has_single_link(&file);
        if !private_receipt {
            return Err("package_receipt_invalid");
        }
        let text = crate::files::read_text(&file, &metadata, 4096)?;
        let ekdys_core::JsonObject(receipt): ekdys_core::JsonObject<Receipt> =
            serde_json::from_str(&text).map_err(|_| "package_receipt_invalid")?;
        if receipt.version != 1 || receipt.sha256 != digest {
            return Err("package_receipt_invalid");
        }
        Ok(receipt.origin)
    }
}

enum Content {
    Script,
    Pack { offset: usize, bytes: usize },
    Index,
    Receipt,
    Manifest,
}

// A single deterministic order for both publication and retirement. Walk the
// layout lazily so even a large installation never needs a list of filenames.
fn members(main: PluginEntry, layout: Layout) -> impl Iterator<Item = (String, Content)> {
    let packs = layout.packs().map(|part| {
        (
            part.name,
            Content::Pack {
                offset: part.offset,
                bytes: part.bytes,
            },
        )
    });
    let index = (layout.total() != 0).then(|| (RESOURCE_INDEX.to_owned(), Content::Index));
    std::iter::once((main.filename().to_owned(), Content::Script))
        .chain(packs)
        .chain(index)
        .chain([
            (INSTALL_RECEIPT_FILE.to_owned(), Content::Receipt),
            (PENDING_MANIFEST.to_owned(), Content::Manifest),
        ])
}

impl Content {
    fn publish(
        self,
        plan: &Plan<'_>,
        file: &mut File,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let package = plan.package;
        let mut write = |bytes: &[u8]| file.write_all(bytes).map_err(publication_error);
        match self {
            Self::Script => write(package.source.as_bytes())?,
            Self::Manifest => write(package.manifest_text.as_bytes())?,
            Self::Receipt => write(plan.receipt)?,
            Self::Index => package.resources.visit_index(|chunk| {
                check()?;
                write(chunk)
            })?,
            Self::Pack {
                mut offset,
                bytes: mut remaining,
            } => {
                let mut scratch = vec![0; CHUNK.min(remaining)];
                while remaining != 0 {
                    check()?;
                    let chunk = &mut scratch[..CHUNK.min(remaining)];
                    package.resources.read_exact_at(offset, chunk)?;
                    write(chunk)?;
                    remaining -= chunk.len();
                    offset += chunk.len();
                }
            }
        }
        file.sync_all().map_err(publication_error)
    }
}

fn publication_error(error: std::io::Error) -> &'static str {
    match crate::payload::storage_error(error) {
        "package_disk_full" => "package_disk_full",
        _ => "package_publication_failed",
    }
}

struct Plan<'a> {
    package: &'a Package,
    receipt: &'a [u8],
    tracking: Option<Tracking<'a>>,
}

impl Plan<'_> {
    fn check_destination(&self, parent: &File) -> Result<(), &'static str> {
        let required = self
            .package
            .byte_len()
            .checked_add(self.package.resources.layout.index_bytes())
            .and_then(|size| size.checked_add(self.receipt.len()))
            .ok_or("package_disk_full")?;
        let journal = if self.tracking.is_some() {
            Created::bytes(self.package.resources.layout)?
        } else {
            0
        };
        crate::payload::check_space(
            parent,
            required.checked_add(journal).ok_or("package_disk_full")?,
        )
    }

    fn files(&self) -> impl Iterator<Item = (String, Content)> {
        members(self.package.manifest.main, self.package.resources.layout)
    }
}

impl Package {
    /// Publish a public built package under a private, current-user-owned parent.
    ///
    /// The OS adapter owns the no-replace commit and its cleanup. Success does
    /// not select a server deployment or grant rights.
    pub fn publish_new(
        &self,
        destination: &Path,
        origin: &Origin,
        expected: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.publish(destination, origin, expected, None, check)
    }

    /// The catalog owner keeps a private record across the gap between the
    /// package commit and the separate selection commit.
    pub fn publish_in_library(
        &self,
        packages: &Path,
        records: &Path,
        origin: &Origin,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Installation, &'static str> {
        let digest = encode_hex(self.sha256());
        let mut created = None;
        let tracking = Tracking {
            records,
            created: &mut created,
        };
        let result = self.publish(
            &packages.join(&digest),
            origin,
            &digest,
            Some(tracking),
            check,
        );
        if let Err(error) = result {
            if let Some(owner) = created {
                owner.reclaim(packages, records)?;
            }
            return Err(error);
        }
        created.ok_or(ownership::CLEANUP)
    }

    fn publish(
        &self,
        destination: &Path,
        origin: &Origin,
        expected: &str,
        tracking: Option<Tracking<'_>>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.require_sha256(expected)?;
        let receipt = Receipt {
            version: 1,
            sha256: encode_hex(self.sha256()),
            origin: origin.clone(),
        };
        let receipt = serde_json::to_vec(&receipt).map_err(|_| "package_publication_failed")?;
        publish(
            Plan {
                package: self,
                receipt: &receipt,
                tracking,
            },
            destination,
            check,
        )
    }
}
