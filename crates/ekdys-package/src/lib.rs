//! Bounded plugin package parsing, fingerprinting and publication.

use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_core::{MAX_MANIFEST_BYTES, Manifest, PluginProgram, ResourceReader};
use ring::digest::{Context, SHA256};
use source::Origin;
use std::{borrow::Cow, fmt, path::Path};

mod archive;
mod files;
mod payload;
mod resources;
pub use payload::{HashedPayload, MAX_EXACT_BYTES, Payload};
use resources::Resources;
pub use resources::{Layout as ResourceLayout, RESOURCE_INDEX, ResourceWriter};
#[cfg(any(unix, windows))]
mod publication;
#[cfg(any(unix, windows))]
pub use publication::Installation;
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
    resources: Resources,
    sha256: [u8; 32],
}

impl fmt::Debug for Package {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Package")
            .field("name", &self.manifest.name)
            .finish_non_exhaustive()
    }
}

/// Optional display artwork in the verified resource bundle. Keep the encoded
/// preview within a single existing management response (including metadata).
pub const MAX_LOGO_BYTES: usize = 1792;

fn entry<'a>(
    manifest: &'a Manifest,
    name: &str,
) -> Option<(usize, &'a ekdys_core::PluginResource)> {
    let mut offset = 0;
    for resource in &manifest.resources {
        if resource.name == name {
            return Some((offset, resource));
        }
        offset += resource.bytes;
    }
    None
}

fn logo_entry(manifest: &Manifest) -> Option<(usize, &ekdys_core::PluginResource)> {
    entry(manifest, "logo.png").filter(|(_, resource)| resource.bytes <= MAX_LOGO_BYTES)
}

/// One admitted entry borrowed from its package. Callers cannot address
/// adjacent resources or keep a file handle after the package is dropped.
pub struct Resource<'a> {
    reader: &'a Resources,
    offset: usize,
    bytes: usize,
}

impl Resource<'_> {
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

impl ResourceReader for Resource<'_> {
    fn read_exact_at(&self, position: usize, output: &mut [u8]) -> Result<(), &'static str> {
        if position > self.bytes || output.len() > self.bytes - position {
            return Err("package_resource_range");
        }
        self.reader.read_exact_at(self.offset + position, output)
    }
}

pub fn declares_logo(manifest: &Manifest) -> bool {
    logo_entry(manifest).is_some()
}

impl Package {
    pub fn resource(&self, name: &str) -> Option<Resource<'_>> {
        let (offset, resource) = entry(self.manifest(), name)?;
        Some(Resource {
            reader: &self.resources,
            offset,
            bytes: resource.bytes,
        })
    }

    pub fn logo(&self) -> Result<Option<Vec<u8>>, &'static str> {
        let Some((offset, resource)) = logo_entry(self.manifest()) else {
            return Ok(None);
        };
        let mut bytes = vec![0; resource.bytes];
        self.resources.read_exact_at(offset, &mut bytes)?;
        Ok(Some(bytes))
    }

    /// Inspect a deployment's manifest, declared size and fingerprint without
    /// admitting its resources or changing its file permissions.
    pub fn read_metadata(path: &Path) -> Result<(Manifest, usize, [u8; 32]), &'static str> {
        let (_, package) = PackageSource::open(path, None)?;
        package.metadata()
    }

    /// Read only the artwork of the selected deployment, after rechecking
    /// the manifest and entry point against the displayed fingerprint.
    #[cfg(any(unix, windows))]
    pub fn read_logo(path: &Path, expected: &str) -> Result<Option<Vec<u8>>, &'static str> {
        let (directory, package) = PackageSource::open(path, Some(expected))?;
        package.logo(&directory)
    }

    /// Authenticate the catalog selection and the displayed resource without
    /// reading unrelated payloads or starting a plugin instance.
    #[cfg(any(unix, windows))]
    pub fn read_installed_logo(
        path: &Path,
        expected: &str,
    ) -> Result<Option<Vec<u8>>, &'static str> {
        Self::with_installed_source(path, expected, |directory, package| {
            package.logo(&directory)
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn program(&self) -> PluginProgram<'_> {
        PluginProgram {
            main: self.manifest.main,
            source: self.source(),
            resources: &self.manifest.resources,
            reader: (self.resources.len() != 0).then_some(&self.resources),
        }
    }

    /// Size of the exact package payload kept by a pending local update.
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
        Self::read_checked(directory, &|| Ok(()))
    }

    pub fn read_checked(
        directory: &Path,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        check()?;
        let (directory, package) = PackageSource::open(directory, None)?;
        package.load_resources(|resources| resources.directory(&directory), check)
    }

    /// Read the package and resolve its update origin within the same directory.
    pub fn read_for_update(
        path: &Path,
        expected: Option<&str>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(Self, Origin), &'static str> {
        let (directory, source) = PackageSource::open(path, expected)?;
        let package = source.load_resources(|resources| resources.directory(&directory), check)?;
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

    pub fn read_with_source(
        text: String,
        read: impl FnOnce(&Manifest) -> Result<String, &'static str>,
    ) -> Result<Self, &'static str> {
        Self::read_with_resources(text, read, |_| Err("package_resources_missing"), &|| Ok(()))
    }

    pub fn read_with_resources(
        text: String,
        read: impl FnOnce(&Manifest) -> Result<String, &'static str>,
        resources: impl FnOnce(&mut ResourceWriter<'_>) -> Result<(), &'static str>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        PackageSource::read(Cow::Owned(text), read)?.load_resources(resources, check)
    }

    pub fn from_parts(text: &str, source: String) -> Result<Self, &'static str> {
        check_size(text, &source)?;
        PackageSource::read(Cow::Borrowed(text), |_| Ok(source))?
            .load_resources(|_| Err("package_resources_missing"), &|| Ok(()))
    }

    /// Only the host's private installation directory uses this entry point.
    /// Validate the selected manifest on the same open descriptor.
    #[cfg(any(unix, windows))]
    pub fn read_installed(directory: &Path, expected: &str) -> Result<Self, &'static str> {
        Self::with_installed_source(directory, expected, |opened, package| {
            let resources = Resources::installed(directory, &opened, &package.manifest)?;
            package.assemble(resources)
        })
    }

    /// Return verified catalog metadata without retaining the resource archive.
    #[cfg(any(unix, windows))]
    pub fn read_installed_metadata(
        directory: &Path,
        expected: &str,
    ) -> Result<(Manifest, usize), &'static str> {
        Self::with_installed_source(directory, expected, |_, package| {
            let (manifest, bytes, _) = package.metadata()?;
            Ok((manifest, bytes))
        })
    }

    #[cfg(any(unix, windows))]
    fn with_installed_source<T>(
        path: &Path,
        expected: &str,
        inspect: impl FnOnce(files::Directory, PackageSource) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let directory = files::Directory::open_private(path)?;
        let (file, metadata) = directory.open_regular(PLUGIN_MANIFEST_FILE, MAX_MANIFEST_BYTES)?;
        let text = files::read_text(&file, &metadata, MAX_MANIFEST_BYTES)?;
        let package = PackageSource::from_directory(&directory, text, Some(expected))?;
        let result = inspect(directory, package)?;
        files::validate_installed_manifest(&file, &metadata)?;
        Ok(result)
    }
}

/// Parsed manifest and entry point. Their fingerprint selects the resource declarations.
struct PackageSource {
    manifest: Manifest,
    text: String,
    source: String,
    sha256: [u8; 32],
}

fn checked_package_size(code: usize, resources: usize) -> Result<usize, &'static str> {
    code.checked_add(resources)
        .filter(|total| *total <= MAX_EXACT_BYTES)
        .ok_or("package_length_invalid")
}

impl PackageSource {
    fn open(path: &Path, expected: Option<&str>) -> Result<(files::Directory, Self), &'static str> {
        let directory = files::Directory::open(path)?;
        let text = directory.read(PLUGIN_MANIFEST_FILE, MAX_MANIFEST_BYTES)?;
        let package = Self::from_directory(&directory, text, expected)?;
        Ok((directory, package))
    }

    fn metadata(self) -> Result<(Manifest, usize, [u8; 32]), &'static str> {
        let resources = ResourceLayout::for_manifest(&self.manifest)?.total();
        let bytes = checked_package_size(self.text.len() + self.source.len(), resources)?;
        Ok((self.manifest, bytes, self.sha256))
    }

    #[cfg(any(unix, windows))]
    fn logo(&self, directory: &files::Directory) -> Result<Option<Vec<u8>>, &'static str> {
        let Some((offset, entry)) = logo_entry(&self.manifest) else {
            return Ok(None);
        };
        Resources::read_entry(directory, &self.manifest, offset, entry).map(Some)
    }

    fn from_directory(
        directory: &files::Directory,
        text: String,
        expected: Option<&str>,
    ) -> Result<Self, &'static str> {
        let package = Self::read(Cow::Owned(text), |manifest| {
            directory.read(manifest.main.filename(), MAX_SOURCE_BYTES)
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
            text: text.into_owned(),
            source,
            sha256,
        })
    }

    fn load_resources(
        self,
        read: impl FnOnce(&mut ResourceWriter<'_>) -> Result<(), &'static str>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Package, &'static str> {
        let mut writer = ResourceWriter::new(&self.manifest, check)?;
        if !self.manifest.resources.is_empty() {
            read(&mut writer)?;
        }
        let resources = writer.finish()?;
        self.assemble(resources)
    }

    fn assemble(self, resources: Resources) -> Result<Package, &'static str> {
        checked_package_size(self.text.len() + self.source.len(), resources.len())?;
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
