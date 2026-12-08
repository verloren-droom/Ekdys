//! Acquire or copy a candidate and publish it through the private directory transaction.

use super::{Control, acquire_github_files, https};
use ekdys_core::encoding::parse_hex;
use ekdys_package::{
    MAX_ARCHIVE_BYTES, Package,
    source::{Github, Origin},
};
use ekdys_peer::tcp::is_public_ipv4;
use std::{net::Ipv4Addr, path::Path};

/// Independent compressed-artifact and admitted-package expectations. Neither
/// is learned from a response or from the archive being checked.
pub struct ArchiveDigests<'a> {
    pub archive: &'a str,
    pub package: &'a str,
}

impl ArchiveDigests<'_> {
    fn validate(&self) -> Result<(), &'static str> {
        if parse_hex::<32>(self.package).is_none() {
            return Err("package_reference_invalid");
        }
        if parse_hex::<32>(self.archive).is_none() {
            return Err("package_archive_reference_invalid");
        }
        Ok(())
    }
}

/// Copy only an admitted local snapshot into a new destination. Neither source
/// directories nor a failed candidate are adopted as a deployment selection.
pub fn install_local(
    source: &Path,
    destination: &Path,
    expected: &str,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    control.check()?;
    let package = Package::read(source)?;
    package.publish_new(destination, &Origin::Local, expected, &|| control.check())
}

/// Authenticate and decode one bounded public tar.gz, then reuse exact package
/// admission and create-only publication. Archive metadata is never extracted.
pub fn install_archive(
    source: &Path,
    destination: &Path,
    archive_sha256: &str,
    package_sha256: &str,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    ArchiveDigests {
        archive: archive_sha256,
        package: package_sha256,
    }
    .validate()?;
    let package = Package::load_archive(source, archive_sha256, &|| control.check())?;
    package.publish_new(
        destination,
        &Origin::Archive {
            sha256: archive_sha256.into(),
        },
        package_sha256,
        &|| control.check(),
    )
}

/// Authenticate a bounded signed release against an independent current
/// selection, then reuse the original archive admission and publication owner.
pub fn install_signed_archive(
    source: &Path,
    destination: &Path,
    metadata: &Path,
    signature: &str,
    selected: &ekdys_package::release::ReleaseSelection,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    let release =
        crate::package_release::read_release(metadata, signature, selected, &|| control.check())?;
    let current = || {
        control.check()?;
        release.require_current()
    };
    let package = release.load_archive(source, &current)?;
    package.publish_new(
        destination,
        &release.origin(),
        release.package_sha256(),
        &current,
    )?;
    current().map_err(|_| "package_publication_unknown")
}

/// Fetch fixed built files from a public immutable GitHub coordinate.
/// The address and PEM roots come from the trusted operator, not a redirect or
/// response. Certificate chain, name and TLS 1.3 remain mandatory. No DNS task,
/// proxy, archive, hook, dynamic trust enrollment or automatic activation exists.
pub fn install_github(
    source: &Github,
    address: Ipv4Addr,
    roots: &Path,
    destination: &Path,
    expected: &str,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    if !is_public_ipv4(address) {
        return Err("package_address_rejected");
    }
    control.check()?;
    let roots =
        ekdys_private::files::read(roots, 65536, false).map_err(|_| "package_roots_invalid")?;
    let package = acquire_github(source, address, &roots, expected, control)?;
    package.publish_new(
        destination,
        &Origin::Github(source.clone()),
        expected,
        &|| control.check(),
    )
}

fn acquire_github(
    source: &Github,
    address: Ipv4Addr,
    roots: &[u8],
    expected: &str,
    control: &Control<'_>,
) -> Result<Package, &'static str> {
    if !is_public_ipv4(address) {
        return Err("package_address_rejected");
    }
    control.check()?;
    let config = crate::https::configuration(roots, None).map_err(https::error)?;
    acquire_github_files(source, address, &config, Some(expected), control)
}

/// Download one public built tar.gz at a fixed GitHub commit, then authenticate,
/// decode and publish it without creating a temporary archive or unpack tree.
/// The same absolute budget covers TLS, download, decoding and publication.
pub fn install_github_archive(
    source: &Github,
    address: Ipv4Addr,
    roots: &Path,
    destination: &Path,
    expected: ArchiveDigests<'_>,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    if !is_public_ipv4(address) {
        return Err("package_address_rejected");
    }
    acquire_archive(source, destination, expected, control, |path, max| {
        let config = https::configuration(roots)?;
        https::get(source.host(), address, 443, &config, path, max, control)
    })
}

pub(super) fn acquire_archive(
    source: &Github,
    destination: &Path,
    expected: ArchiveDigests<'_>,
    control: &Control<'_>,
    get: impl FnOnce(&str, usize) -> Result<Vec<u8>, &'static str>,
) -> Result<(), &'static str> {
    expected.validate()?;
    control.check()?;
    let bytes = get(&source.archive_path(), MAX_ARCHIVE_BYTES)?;
    control.check()?;
    let (package, _) =
        Package::load_archive_bytes(bytes, Some(expected.archive), &|| control.check())?;
    package.publish_new(
        destination,
        &Origin::GithubArchive {
            source: source.clone(),
            sha256: expected.archive.into(),
        },
        expected.package,
        &|| control.check(),
    )
}
