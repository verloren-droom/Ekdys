//! Bounded plugin package parsing, fingerprinting and publication.

use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_core::{
    MAX_MANIFEST_BYTES, Manifest, PLUGIN_RESOURCES_FILE, PluginProgram, plugin_resource_bytes,
};
use ring::digest::{Context, SHA256, digest};
use source::Origin;
use std::{borrow::Cow, fmt, path::Path};

mod archive;
mod files;
pub use archive::MAX_ARCHIVE_BYTES;
#[cfg(any(unix, windows))]
mod publication;
pub mod release;
pub mod source;

pub use ekdys_core::MAX_PLUGIN_SOURCE_BYTES as MAX_SOURCE_BYTES;
pub const PLUGIN_MANIFEST_FILE: &str = "plugin.json";
const INSTALL_RECEIPT_FILE: &str = "source.json";
/// Owns the parsed manifest, exact source and fingerprint, without runtime grants.
pub struct Package {
    manifest: Manifest,
    #[cfg(any(unix, windows))]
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
        Self::with_installed_source(path, expected, |directory, package| {
            let manifest = package.manifest;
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
        Self::read_directory(&directory, text, None)
    }

    /// Read the package and resolve its update origin within the same directory.
    pub fn read_for_update(
        path: &Path,
        expected: Option<&str>,
    ) -> Result<(Self, Origin), &'static str> {
        let directory = files::Directory::open(path)?;
        let text = directory.read(PLUGIN_MANIFEST_FILE, MAX_MANIFEST_BYTES)?;
        let package = Self::read_directory(&directory, text, expected)?;
        if !directory.has_install_receipt()? {
            return Ok((package, Origin::Local));
        }
        #[cfg(any(unix, windows))]
        {
            let origin = Origin::read_receipt(&directory, &encode_hex(package.sha256()))?;
            Ok((package, origin))
        }
        #[cfg(not(any(unix, windows)))]
        Err("package_operation_unavailable")
    }

    fn read_directory(
        directory: &files::Directory,
        text: String,
        expected: Option<&str>,
    ) -> Result<Self, &'static str> {
        let package = PackageSource::from_directory(directory, text, expected)?;
        package.load_resources(|limit| directory.read_bytes(PLUGIN_RESOURCES_FILE, limit))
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
        PackageSource::read(Cow::Owned(text), read)?.load_resources(resources)
    }

    pub fn from_parts(text: &str, source: String) -> Result<Self, &'static str> {
        Self::from_parts_with_resources(text, source, Vec::new())
    }

    pub fn from_parts_with_resources<'a>(
        text: impl Into<Cow<'a, str>>,
        source: String,
        resources: Vec<u8>,
    ) -> Result<Self, &'static str> {
        let text = text.into();
        check_size(&text, &source)?;
        PackageSource::read(text, |_| Ok(source))?.with_resources(resources)
    }

    /// Only the host's private installation directory uses this entry point.
    /// An older writable copy is sealed on its already verified descriptor.
    #[cfg(unix)]
    pub fn read_installed(directory: &Path, expected: &str) -> Result<Self, &'static str> {
        Self::with_installed_source(directory, expected, |directory, package| {
            package.load_resources(|limit| directory.read_bytes(PLUGIN_RESOURCES_FILE, limit))
        })
    }

    /// Return verified catalog metadata without retaining the resource archive.
    #[cfg(unix)]
    pub fn read_installed_metadata(
        directory: &Path,
        expected: &str,
    ) -> Result<(Manifest, usize), &'static str> {
        Self::with_installed_source(directory, expected, |directory, package| {
            let bytes = package.text.len() + package.source.len();
            let manifest = package.manifest;
            let size = plugin_resource_bytes(&manifest.resources).ok_or("invalid_manifest")?;
            if size != 0 {
                files::verify_resource_file(directory, &manifest.resources, size)?;
            }
            Ok((manifest, bytes + size))
        })
    }

    #[cfg(unix)]
    fn with_installed_source<T>(
        path: &Path,
        expected: &str,
        inspect: impl FnOnce(&files::Directory, PackageSource) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let directory = files::Directory::open_private(path)?;
        let (file, metadata) = directory.open_regular(PLUGIN_MANIFEST_FILE, MAX_MANIFEST_BYTES)?;
        let text = files::read_text(&file, &metadata, MAX_MANIFEST_BYTES)?;
        let package = PackageSource::from_directory(&directory, text, Some(expected))?;
        let result = inspect(&directory, package)?;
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
}

/// Parsed manifest and entry point. Their fingerprint selects the resource declarations.
struct PackageSource {
    manifest: Manifest,
    #[cfg(any(unix, windows))]
    text: String,
    source: String,
    sha256: [u8; 32],
}

impl PackageSource {
    fn from_directory(
        directory: &files::Directory,
        text: String,
        expected: Option<&str>,
    ) -> Result<Self, &'static str> {
        let package = Self::read(Cow::Owned(text), |manifest| {
            directory.read(manifest.entry.filename(), MAX_SOURCE_BYTES)
        })?;
        if let Some(expected) = expected {
            compare_sha256(package.sha256, expected)?;
        }
        Ok(package)
    }

    fn read(
        text: Cow<'_, str>,
        read: impl FnOnce(&Manifest) -> Result<String, &'static str>,
    ) -> Result<Self, &'static str> {
        if text.len() > MAX_MANIFEST_BYTES {
            return Err("package_file_rejected");
        }
        let manifest = Manifest::parse(&text).map_err(|_| "invalid_manifest")?;
        let source = read(&manifest)?;
        check_size(&text, &source)?;
        let sha256 = fingerprint(&text, &source);
        Ok(Self {
            manifest,
            #[cfg(any(unix, windows))]
            text: text.into_owned(),
            source,
            sha256,
        })
    }

    fn load_resources(
        self,
        read: impl FnOnce(usize) -> Result<Vec<u8>, &'static str>,
    ) -> Result<Package, &'static str> {
        let size = plugin_resource_bytes(&self.manifest.resources).ok_or("invalid_manifest")?;
        let resources = if size == 0 { Vec::new() } else { read(size)? };
        self.with_resources(resources)
    }

    fn with_resources(self, resources: Vec<u8>) -> Result<Package, &'static str> {
        let mut remaining = resources.as_slice();
        for resource in &self.manifest.resources {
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
        Ok(Package {
            manifest: self.manifest,
            #[cfg(any(unix, windows))]
            manifest_text: self.text,
            source: self.source,
            resources,
            sha256: self.sha256,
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
