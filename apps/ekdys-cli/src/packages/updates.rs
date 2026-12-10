//! The installed, digest-verified manifest declares the update channel.
use super::{Control, Github, Package, acquire_tracked_update};
use ekdys_core::{GithubSource, Manifest, Repository, encoding::encode_hex};
use ekdys_package::source::Origin;
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn validate_candidate(old: &Manifest, next: &Manifest) -> Result<(), &'static str> {
    if old.id != next.id || old.publisher != next.publisher || old.target != next.target {
        return Err("plugin_update_identity");
    }
    if old.repository != next.repository {
        return Err("plugin_update_source_changed");
    }
    Ok(())
}

fn installed_coordinate<'a>(
    channel: &GithubSource,
    origin: &'a Origin,
) -> Result<Option<&'a Github>, &'static str> {
    let source = match origin {
        Origin::Github(source)
        | Origin::GithubTracked(source)
        | Origin::GithubArchive { source, .. } => source,
        _ => return Ok(None),
    };
    if Github::parse(
        &channel.repository_url(),
        source.commit(),
        channel.directory(),
    )? != *source
    {
        return Err("plugin_update_source_mismatch");
    }
    Ok(Some(source))
}

type CheckedUpdate = (Value, Option<(Origin, Package)>);

pub(crate) fn check_update(
    current: &Package,
    origin: &Origin,
    control: &Control<'_>,
) -> Result<CheckedUpdate, &'static str> {
    let manifest = current.manifest();
    let unavailable = || (json!({"status":"plugin_update_unavailable"}), None);
    let Some(repository) = manifest.repository.as_deref() else {
        return Ok(unavailable());
    };
    if matches!(origin, Origin::SignedArchive { .. }) {
        return Ok(unavailable());
    }
    let source = Repository::parse(repository).ok_or("package_source_invalid")?;
    let Some(channel) = source.github() else {
        return Ok((
            json!({"status":"plugin_update_unsupported_repository"}),
            None,
        ));
    };
    let installed = installed_coordinate(&channel, origin)?;
    find_update(
        &channel,
        installed,
        repository,
        current.sha256(),
        control,
        |next| validate_candidate(manifest, next),
    )
}

#[cfg(any(unix, windows))]
pub(crate) fn check_server_update(
    id: &str,
    publisher: &str,
    sha256: &str,
    repository: &str,
    control: &Control<'_>,
) -> Result<Value, &'static str> {
    let digest = ekdys_core::encoding::parse_hex::<32>(sha256).ok_or("package_digest_invalid")?;
    let source = Repository::parse(repository).ok_or("package_source_invalid")?;
    let Some(channel) = source.github() else {
        return Ok(json!({"status":"plugin_update_unsupported_repository"}));
    };
    let (report, _) = find_update(&channel, None, repository, &digest, control, |next| {
        if next.id != id || next.publisher != publisher || next.target != "server" {
            return Err("plugin_update_identity");
        }
        if next.repository.as_deref() != Some(repository) {
            return Err("plugin_update_source_changed");
        }
        Ok(())
    })?;
    Ok(report)
}

fn find_update(
    channel: &GithubSource,
    installed: Option<&Github>,
    repository: &str,
    digest: &[u8; 32],
    control: &Control<'_>,
    verify: impl FnOnce(&Manifest) -> Result<(), &'static str>,
) -> Result<CheckedUpdate, &'static str> {
    let unchanged = || (json!({"status":"plugin_update_current"}), None);
    let Some((coordinate, package)) = acquire_tracked_update(channel, installed, control)? else {
        return Ok(unchanged());
    };
    control.stage(super::Stage::Verifying)?;
    verify(package.manifest())?;
    if digest == package.sha256() {
        return Ok(unchanged());
    }
    let response = json!({"status":"plugin_update_available","sha256":encode_hex(package.sha256()),
        "commit":coordinate.commit(), "repository":repository, "version":package.manifest().version});
    Ok((response, Some((Origin::GithubTracked(coordinate), package))))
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
    let (current, origin) = Package::read_for_update(directory, expected)?;
    control.check()?;
    let (report, _) = check_update(&current, &origin, control)?;
    control.check()?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_updates_preserve_the_installed_channel() {
        let commit = "ab".repeat(20);
        let repository = "https://github.com/example/extensions";
        for role in ["client", "server"] {
            let raw = json!({
                "formatVersion": 1, "apiVersion": 1, "id": "dev.example.extension",
                "publisher": "dev.example", "version": "0.1.1", "target": role,
                "entry": "plugin.js", "permissions": [],
                "repository": format!("{repository}#branch=stable&path=dist/{role}"),
            })
            .to_string();
            let manifest = Manifest::parse(&raw).unwrap();
            let channel = &Repository::parse(manifest.repository.as_deref().unwrap())
                .unwrap()
                .github()
                .unwrap();
            assert_eq!(channel.repository_url(), repository);
            assert_eq!(channel.branch.as_deref(), Some("stable"));
            assert_eq!(
                GithubSource::from_url(manifest.repository.as_deref().unwrap()).as_ref(),
                Some(channel)
            );
            assert_eq!(channel.directory(), format!("dist/{role}"));
            assert_eq!(installed_coordinate(channel, &Origin::Local).unwrap(), None);
            let coordinate =
                Github::parse(&channel.repository_url(), &commit, channel.directory()).unwrap();
            assert_eq!(
                installed_coordinate(channel, &Origin::GithubTracked(coordinate.clone())).unwrap(),
                Some(&coordinate)
            );
            for changed in [
                Github::parse(
                    "https://github.com/other/source",
                    &commit,
                    channel.directory(),
                )
                .unwrap(),
                Github::parse(&channel.repository_url(), &commit, "other").unwrap(),
            ] {
                assert_eq!(
                    installed_coordinate(channel, &Origin::Github(changed)),
                    Err("plugin_update_source_mismatch")
                );
            }
            let default_branch =
                Repository::parse("https://github.com/owner/repo#path=dist").unwrap();
            assert_eq!(default_branch.github().unwrap().branch, None);
            let foreign =
                Package::from_parts(&raw.replace("github.com", "gitlab.com"), "void 0".into())
                    .unwrap();
            let (report, candidate) =
                check_update(&foreign, &Origin::Local, &Control::new(&|| true)).unwrap();
            assert_eq!(report["status"], "plugin_update_unsupported_repository");
            assert!(candidate.is_none());
            for altered in [
                None,
                Some("https://gitlab.com/other/repo".to_owned()),
                Some(format!(
                    "{}#branch=other&path={}",
                    channel.repository_url(),
                    channel.directory()
                )),
                Some(format!(
                    "{}#branch=stable&path=other",
                    channel.repository_url()
                )),
            ] {
                let mut next = manifest.clone();
                next.repository = altered;
                assert_eq!(
                    validate_candidate(&manifest, &next),
                    Err("plugin_update_source_changed")
                );
            }
        }
    }
}
