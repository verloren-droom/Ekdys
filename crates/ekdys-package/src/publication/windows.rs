//! Create-only package publication on private NTFS directories.

use ekdys_private::files::{
    PrivateSecurity, delete_owned, file_identity, local_ntfs_path, open_directory,
    remove_selected_file, rename_owned,
};
use std::{ffi::OsStr, fs::File, io, path::Path};

fn commit_manifest(manifest: &File, destination: &Path) -> Result<(), &'static str> {
    rename_owned(manifest, destination, false).map_err(|_| "package_publication_unknown")?;
    let mut permissions = manifest
        .metadata()
        .map_err(|_| "package_publication_unknown")?
        .permissions();
    permissions.set_readonly(true);
    manifest
        .set_permissions(permissions)
        .and_then(|()| manifest.sync_all())
        .map_err(|_| "package_publication_unknown")
}

pub(super) fn publish(
    mut plan: super::Plan<'_>,
    destination: &Path,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    check()?;
    let name = destination
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or("package_destination_invalid")?;
    if !valid_directory_name(name)
        || destination
            .as_os_str()
            .as_encoded_bytes()
            .last()
            .is_some_and(|byte| matches!(byte, b'/' | b'\\' | b'.' | b' '))
    {
        return Err("package_destination_invalid");
    }

    let parent_path = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = open_directory(parent_path, false).map_err(|_| "package_destination_invalid")?;
    let security =
        PrivateSecurity::current_user().map_err(|_| "package_destination_private_required")?;
    if !security.owns(&parent) {
        return Err("package_destination_private_required");
    }
    let destination = local_ntfs_path(&parent)
        .map_err(|error| match error.kind() {
            io::ErrorKind::Unsupported => "package_destination_filesystem_unsupported",
            _ => "package_destination_invalid",
        })?
        .join(name);
    check()?;

    plan.check_destination(&parent)?;
    if let Err(error) = security.create_directory(&destination) {
        return Err(if error.kind() == io::ErrorKind::AlreadyExists {
            "package_destination_exists"
        } else {
            super::publication_error(error)
        });
    }

    let directory =
        open_directory(&destination, true).map_err(|_| "package_publication_cleanup_failed")?;
    let mut created = super::Created::default();
    let mut pending = None;
    let result = (|| {
        if !security.owns(&directory) {
            return Err("package_destination_private_required");
        }
        created.start(&mut plan, &directory)?;
        for (name, content) in plan.files() {
            check()?;
            let path = destination.join(&name);
            let mut file = security
                .create_publication_file(&path)
                .map_err(super::publication_error)?;
            let is_manifest = matches!(content, super::Content::Manifest);
            created.record(name, &file)?;
            if !security.owns(&file) {
                return Err("package_destination_private_required");
            }
            content.publish(&plan, &mut file, check)?;
            if is_manifest {
                pending = Some(file);
            }
        }
        check()
    })();
    if let Err(code) = result {
        drop(pending);
        return if created.cleanup(&directory, || delete_owned(&directory)) {
            Err(code)
        } else {
            Err("package_publication_cleanup_failed")
        };
    }
    let manifest = pending
        .as_ref()
        .ok_or("package_publication_cleanup_failed")?;
    commit_manifest(manifest, &destination.join(crate::PLUGIN_MANIFEST_FILE))
}

fn valid_directory_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name
            .bytes()
            .any(|byte| byte < 32 || b"<>:\"/\\|?*".contains(&byte))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    !(matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        }))
}

pub(super) fn retirement_directory(path: &Path) -> Result<File, &'static str> {
    let directory = open_directory(path, true).map_err(|_| super::ownership::CLEANUP)?;
    if !ekdys_private::files::has_private_access(&directory) {
        return Err(super::ownership::CLEANUP);
    }
    Ok(directory)
}

pub(super) fn remove_member(directory: &File, name: &str, owner: &super::ownership::Id) -> bool {
    let Ok(root) = local_ntfs_path(directory) else {
        return false;
    };
    let path = root.join(name);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
        Ok(metadata) if metadata.is_file() => {}
        _ => return false,
    }
    let Ok((file, _)) = ekdys_private::files::open_public(&path) else {
        return false;
    };
    let Ok(id) = file_identity(&file) else {
        return false;
    };
    let Ok(security) = PrivateSecurity::current_user() else {
        return false;
    };
    super::ownership::identity(&file).is_ok_and(|current| current == *owner)
        && remove_selected_file(&path, &security, Some(id)).is_ok()
}
