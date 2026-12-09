//! Publish admitted public bytes into a new directory, never replace an install.

use crate::{INSTALL_RECEIPT_FILE, Package, source::Origin};
use ekdys_core::{PLUGIN_RESOURCES_FILE, encoding::encode_hex};
use std::path::Path;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;

const PENDING_MANIFEST: &str = "plugin.pending";
#[cfg(unix)]
use unix::publish;
#[cfg(windows)]
use windows::publish;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    sha256: String,
    origin: Origin,
}

use crate::files::Directory;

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
        self.require_sha256(expected)?;
        let receipt = Receipt {
            version: 1,
            sha256: encode_hex(self.sha256()),
            origin: origin.clone(),
        };
        let receipt = serde_json::to_vec(&receipt).map_err(|_| "package_publication_failed")?;
        publish(
            [
                (self.manifest.entry.filename(), self.source.as_bytes()),
                (PLUGIN_RESOURCES_FILE, self.resources()),
                (INSTALL_RECEIPT_FILE, &receipt),
                (PENDING_MANIFEST, self.manifest_text.as_bytes()),
            ],
            destination,
            check,
        )
    }
}
