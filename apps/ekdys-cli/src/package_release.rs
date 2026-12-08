//! Read and authenticate an independently selected public plugin release record.
use ekdys_core::encoding::parse_hex;
use ekdys_package::release::{MAX_RELEASE_BYTES, ReleaseSelection, SelectedRelease};
use std::path::Path;

pub fn read_release(
    metadata: &Path,
    signature: &str,
    selected: &ReleaseSelection,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<SelectedRelease, &'static str> {
    if parse_hex::<64>(signature).is_none() {
        return Err("package_release_signature_invalid");
    }
    check()?;
    let bytes = ekdys_private::files::read(metadata, MAX_RELEASE_BYTES, false)
        .map_err(|_| "package_release_invalid")?;
    let raw = std::str::from_utf8(&bytes).map_err(|_| "package_release_invalid")?;
    let release = selected.verify(raw, signature)?;
    check()?;
    Ok(release)
}
