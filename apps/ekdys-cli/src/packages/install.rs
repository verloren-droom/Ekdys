//! Acquire or copy a candidate and publish it through the private directory transaction.

use super::Control;
use ekdys_core::encoding::parse_hex;
use ekdys_package::{Package, source::Origin};
use std::path::Path;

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
    let package = Package::read_checked(source, &|| control.advance())?;
    package.publish_new(destination, &Origin::Local, expected, &|| control.advance())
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
    let package = Package::load_archive(source, archive_sha256, &|| control.advance())?;
    package.publish_new(
        destination,
        &Origin::Archive {
            sha256: archive_sha256.into(),
        },
        package_sha256,
        &|| control.advance(),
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
        crate::package_release::read_release(metadata, signature, selected, &|| control.advance())?;
    let current = || {
        control.advance()?;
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
