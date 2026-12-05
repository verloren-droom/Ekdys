//! Bounded plugin package parsing, fingerprinting and publication.

use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_core::{
    MAX_MANIFEST_BYTES, Manifest, PLUGIN_RESOURCES_FILE, PluginProgram, plugin_resource_bytes,
};
use ring::digest::{Context, SHA256, digest};
use std::{borrow::Cow, fmt, path::Path};

mod archive;
mod files;
pub use archive::MAX_ARCHIVE_BYTES;
#[cfg(unix)]
mod publication;
pub mod release;
pub mod source;

pub use ekdys_core::MAX_PLUGIN_SOURCE_BYTES as MAX_SOURCE_BYTES;
pub const PLUGIN_MANIFEST_FILE: &str = "plugin.json";
/// Owns the parsed manifest, exact source and fingerprint, without runtime grants.
pub struct Package {
    manifest: Manifest,
    #[cfg(unix)]
    manifest_text: String,
    source: String,
    resources: Vec<u8>,
    sha256: [u8; 32],
}

impl fmt::Debug for Package {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Package")
            .field("id", &self.manifest.id)
            .finish_non_exhaustive()
    }
}

/// Optional display artwork in the verified resource bundle. Keep the encoded
/// preview within a single existing management response (including metadata).
pub const MAX_LOGO_BYTES: usize = 1792;

fn logo_entry(manifest: &Manifest) -> Option<(usize, &ekdys_core::PluginResource)> {
    let mut offset = 0;
    for resource in &manifest.resources {
        if resource.name == "logo.png" && resource.bytes <= MAX_LOGO_BYTES {
            return Some((offset, resource));
        }
        offset += resource.bytes;
    }
    None
}

pub fn declares_logo(manifest: &Manifest) -> bool {
    logo_entry(manifest).is_some()
}

impl Package {
    pub fn logo(&self) -> Option<&[u8]> {
        let (offset, resource) = logo_entry(self.manifest())?;
        self.resources().get(offset..offset + resource.bytes)
    }

    /// Authenticate the catalog selection and the displayed resource without
    /// reading unrelated payloads or starting a plugin instance.
    #[cfg(unix)]
    pub fn read_installed_logo(
        path: &Path,
        expected: &str,
    ) -> Result<Option<Vec<u8>>, &'static str> {
        use std::os::unix::fs::FileExt;
        Self::with_installed_manifest(path, |directory, text| {
            let manifest = Manifest::parse(&text).map_err(|_| "invalid_manifest")?;
            let source = directory.read(manifest.entry.filename(), MAX_SOURCE_BYTES)?;
            compare_sha256(fingerprint(&text, &source), expected)?;
            let Some((offset, entry)) = logo_entry(&manifest) else {
                return Ok(None);
            };
            let size = plugin_resource_bytes(&manifest.resources).ok_or("invalid_manifest")?;
            let (file, metadata) = directory.open_regular(PLUGIN_RESOURCES_FILE, size)?;
            if metadata.len() != size as u64 {
                return Err("package_resources_missing");
            }
            let mut bytes = vec![0; entry.bytes];
            file.read_exact_at(&mut bytes, offset as u64)
                .map_err(|_| "package_unreadable")?;
            let sha256 = parse_hex::<32>(&entry.sha256).ok_or("invalid_manifest")?;
            if digest(&SHA256, &bytes).as_ref() != sha256 {
                return Err("package_resource_mismatch");
            }
            Ok(Some(bytes))
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn resources(&self) -> &[u8] {
        &self.resources
    }

    pub fn program(&self) -> PluginProgram<'_> {
        PluginProgram {
            entry: self.manifest.entry,
            source: self.source(),
            resources: &self.manifest.resources,
            resource_bytes: self.resources(),
        }
    }

    /// Size of the exact package payload kept by a pending local update.
    #[cfg(unix)]
    pub fn byte_len(&self) -> usize {
        self.manifest_text.len() + self.source.len() + self.resources.len()
    }

    /// Digest of the exact manifest and source, including the declared resource digests.
    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }

    /// Compare the snapshot with an independently supplied package digest.
    pub fn require_sha256(&self, expected: &str) -> Result<(), &'static str> {
        compare_sha256(self.sha256, expected)
    }

    pub fn read(directory: &Path) -> Result<Self, &'static str> {
        let directory = files::Directory::open(directory)?;
        let text = directory.read(PLUGIN_MANIFEST_FILE, MAX_MANIFEST_BYTES)?;
        Self::read_directory(&directory, text)
    }

    fn read_directory(directory: &files::Directory, text: String) -> Result<Self, &'static str> {
        Self::read_with_resources(
            text,
            |manifest| directory.read(manifest.entry.filename(), MAX_SOURCE_BYTES),
            |limit| directory.read_bytes(PLUGIN_RESOURCES_FILE, limit),
        )
    }

    pub fn read_with_source(
        text: String,
        read: impl FnOnce(&Manifest) -> Result<String, &'static str>,
    ) -> Result<Self, &'static str> {
        Self::read_with_resources(text, read, |_| Err("package_resources_missing"))
    }

    pub fn read_with_resources(
        text: String,
        read: impl FnOnce(&Manifest) -> Result<String, &'static str>,
        resources: impl FnOnce(usize) -> Result<Vec<u8>, &'static str>,
    ) -> Result<Self, &'static str> {
        if text.len() > MAX_MANIFEST_BYTES {
            return Err("package_file_rejected");
        }
        let manifest = Manifest::parse(&text).map_err(|_| "invalid_manifest")?;
        let source = read(&manifest)?;
        check_size(&text, &source)?;
        let size = plugin_resource_bytes(&manifest.resources).ok_or("invalid_manifest")?;
        let bytes = if size == 0 {
            Vec::new()
        } else {
            resources(size)?
        };
        Self::from_parsed(manifest, Cow::Owned(text), source, bytes)
    }

    pub fn from_parts(text: &str, source: String) -> Result<Self, &'static str> {
        Self::from_parts_with_resources(text, source, Vec::new())
    }

    pub fn from_parts_with_resources(
        text: &str,
        source: String,
        resources: Vec<u8>,
    ) -> Result<Self, &'static str> {
        check_size(text, &source)?;
        let manifest = Manifest::parse(text).map_err(|_| "invalid_manifest")?;
        Self::from_parsed(manifest, Cow::Borrowed(text), source, resources)
    }

    /// Only the host's private installation directory uses this entry point.
    /// An older writable copy is sealed on its already verified descriptor.
    #[cfg(unix)]
    pub fn read_installed(directory: &Path, expected: &str) -> Result<Self, &'static str> {
        Self::with_installed_manifest(directory, |directory, text| {
            let package = Self::read_directory(directory, text)?;
            package.require_sha256(expected)?;
            Ok(package)
        })
    }

    /// Return verified catalog metadata without retaining the resource archive.
    #[cfg(unix)]
    pub fn read_installed_metadata(
        directory: &Path,
        expected: &str,
    ) -> Result<(Manifest, usize), &'static str> {
        Self::with_installed_manifest(directory, |directory, text| {
            let manifest = Manifest::parse(&text).map_err(|_| "invalid_manifest")?;
            let source = directory.read(manifest.entry.filename(), MAX_SOURCE_BYTES)?;
            let size = plugin_resource_bytes(&manifest.resources).ok_or("invalid_manifest")?;
            if size != 0 {
                files::verify_resource_file(directory, &manifest.resources, size)?;
            }
            compare_sha256(fingerprint(&text, &source), expected)?;
            Ok((manifest, text.len() + source.len() + size))
        })
    }

    #[cfg(unix)]
    fn with_installed_manifest<T>(
        path: &Path,
        inspect: impl FnOnce(&files::Directory, String) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let directory = files::Directory::open_private(path)?;
        let (file, metadata) = directory.open_regular(PLUGIN_MANIFEST_FILE, MAX_MANIFEST_BYTES)?;
        let text = files::read_text(&file, &metadata, MAX_MANIFEST_BYTES)?;
        let result = inspect(&directory, text)?;
        if metadata.nlink() != 1 || metadata.uid() != nix::unistd::geteuid().as_raw() {
            return Err("package_manifest_protection_failed");
        }
        if metadata.mode() & 0o7777 != 0o400 {
            file.set_permissions(std::fs::Permissions::from_mode(0o400))
                .and_then(|()| file.sync_all())
                .map_err(|_| "package_manifest_protection_failed")?;
        }
        Ok(result)
    }

    fn from_parsed(
        manifest: Manifest,
        text: Cow<'_, str>,
        source: String,
        resources: Vec<u8>,
    ) -> Result<Self, &'static str> {
        let mut remaining = resources.as_slice();
        for resource in &manifest.resources {
            let Some((bytes, tail)) = remaining.split_at_checked(resource.bytes) else {
                return Err("package_resources_missing");
            };
            let expected = parse_hex::<32>(&resource.sha256).ok_or("invalid_manifest")?;
            if digest(&SHA256, bytes).as_ref() != expected {
                return Err("package_resource_mismatch");
            }
            remaining = tail;
        }
        if !remaining.is_empty() {
            return Err("package_resources_invalid");
        }
        let sha256 = fingerprint(&text, &source);
        Ok(Self {
            manifest,
            #[cfg(unix)]
            manifest_text: text.into_owned(),
            source,
            resources,
            sha256,
        })
    }
}

/// Inspect the exact bytes of a local package without admitting it.
pub fn directory_sha256(directory: &Path) -> Result<String, &'static str> {
    Ok(encode_hex(Package::read(directory)?.sha256()))
}

/// A bounded inspection helper. Computing a fingerprint does not admit a package.
pub fn package_sha256(manifest: &str, source: &str) -> Result<String, &'static str> {
    check_size(manifest, source)?;
    Ok(encode_hex(&fingerprint(manifest, source)))
}

fn check_size(manifest: &str, source: &str) -> Result<(), &'static str> {
    if manifest.len() > MAX_MANIFEST_BYTES || source.len() > MAX_SOURCE_BYTES {
        return Err("package_file_rejected");
    }
    Ok(())
}

fn compare_sha256(actual: [u8; 32], expected: &str) -> Result<(), &'static str> {
    if parse_hex(expected) == Some(actual) {
        Ok(())
    } else {
        Err("package_reference_mismatch")
    }
}

fn fingerprint(manifest: &str, source: &str) -> [u8; 32] {
    let mut context = Context::new(&SHA256);
    context.update(b"Ekdys M1 plugin package\0\x01");
    for field in [manifest.as_bytes(), source.as_bytes()] {
        context.update(&(field.len() as u64).to_be_bytes());
        context.update(field);
    }
    let mut bytes = [0; 32];
    bytes.copy_from_slice(context.finish().as_ref());
    bytes
}

#[cfg(test)]
mod tests;
