//! The installed, digest-verified manifest declares the update channel.
use super::{
    Control, Package,
    releases::{self, Selection},
};
use ekdys_core::{Manifest, Repository, encoding::encode_hex};
use ekdys_package::source::Origin;
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn validate_candidate(
    name: &str,
    target: &str,
    source: Option<&str>,
    next: &Manifest,
) -> Result<(), &'static str> {
    if name != next.name || target != next.target {
        return Err("plugin_update_identity");
    }
    if source != next.repository.as_deref() {
        return Err("plugin_update_source_changed");
    }
    Ok(())
}

type CheckedUpdate = (Value, Option<(Origin, Package)>);

pub(crate) fn check_update(
    current: &Package,
    origin: &Origin,
    control: &Control<'_>,
) -> Result<CheckedUpdate, &'static str> {
    let manifest = current.manifest();
    let unavailable = || (json!({"status":"plugin_update_unavailable"}), None);
    if matches!(origin, Origin::SignedArchive { .. }) {
        return Ok(unavailable());
    }
    let Some(value) = manifest.repository.as_deref() else {
        return Ok(unavailable());
    };
    let declared = Repository::parse(value).ok_or("package_source_invalid")?;
    let Some(repository) = declared.github_name() else {
        return Ok((
            json!({"status":"plugin_update_unsupported_repository"}),
            None,
        ));
    };
    let slug = if let Origin::GithubRelease {
        repository: installed,
        tag,
        ..
    } = origin
    {
        let (slug, version) = releases::split_tag(tag).ok_or("plugin_update_source_mismatch")?;
        if repository != installed
            || version != manifest.version
            || declared.release.is_some_and(|declared| declared != slug)
        {
            return Err("plugin_update_source_mismatch");
        }
        slug
    } else if let Some(slug) = declared.release {
        slug
    } else {
        return Ok(unavailable());
    };
    find_update(
        Selection {
            repository,
            slug,
            version: &manifest.version,
        },
        &manifest.name,
        &manifest.target,
        value,
        current.sha256(),
        control,
    )
}

#[cfg(any(unix, windows))]
pub(crate) fn check_server_update(
    name: &str,
    sha256: &str,
    source: &str,
    version: &str,
    control: &Control<'_>,
) -> Result<Value, &'static str> {
    let digest = ekdys_core::encoding::parse_hex::<32>(sha256).ok_or("package_digest_invalid")?;
    let declared = Repository::parse(source).ok_or("package_source_invalid")?;
    let Some(repository) = declared.github_name() else {
        return Ok(json!({"status":"plugin_update_unsupported_repository"}));
    };
    let Some(slug) = declared.release else {
        return Ok(json!({"status":"plugin_update_unavailable"}));
    };
    let (report, _) = find_update(
        Selection {
            repository,
            slug,
            version,
        },
        name,
        "server",
        source,
        &digest,
        control,
    )?;
    Ok(report)
}

fn find_update(
    selection: Selection<'_>,
    name: &str,
    target: &str,
    source: &str,
    digest: &[u8; 32],
    control: &Control<'_>,
) -> Result<CheckedUpdate, &'static str> {
    let unchanged = || (json!({"status":"plugin_update_current"}), None);
    let Some((tag, origin, package)) = releases::acquire_update(selection, target, control)? else {
        return Ok(unchanged());
    };
    let manifest = package.manifest();
    validate_candidate(name, target, Some(source), manifest)?;
    if digest == package.sha256() {
        return Ok(unchanged());
    }
    let response = json!({"status":"plugin_update_available","sha256":encode_hex(package.sha256()),
        "tag":tag, "repository":source, "version":manifest.version});
    Ok((response, Some((origin, package))))
}

/// Inspect a build directory and its declared source. Deployment is separate.
pub fn check_directory_update(
    directory: &Path,
    expected: Option<&str>,
    control: &Control<'_>,
) -> Result<Value, &'static str> {
    if expected.is_some_and(|digest| ekdys_core::encoding::parse_hex::<32>(digest).is_none()) {
        return Err("package_reference_invalid");
    }
    control.check()?;
    let (current, origin) = Package::read_for_update(directory, expected, &|| control.advance())?;
    control.check()?;
    let (report, _) = check_update(&current, &origin, control)?;
    control.check()?;
    Ok(report)
}
