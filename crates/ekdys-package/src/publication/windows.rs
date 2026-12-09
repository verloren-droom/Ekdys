//! Create-only package publication on private NTFS directories.

use super::PLUGIN_RESOURCES_FILE;
use ekdys_private::files::{
    PrivateSecurity, delete_owned, local_ntfs_path, open_directory, rename_owned,
};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    path::Path,
};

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
    files: [(&str, &[u8]); 4],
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

    if let Err(error) = security.create_directory(&destination) {
        return Err(if error.kind() == io::ErrorKind::AlreadyExists {
            "package_destination_exists"
        } else {
            "package_publication_failed"
        });
    }

    let directory =
        open_directory(&destination, true).map_err(|_| "package_publication_cleanup_failed")?;
    let mut created = files.map(|_| None);
    let result = (|| {
        if !security.owns(&directory) {
            return Err("package_destination_private_required");
        }
        for ((name, bytes), slot) in files.into_iter().zip(&mut created) {
            if name == PLUGIN_RESOURCES_FILE && bytes.is_empty() {
                continue;
            }
            check()?;
            let file = security
                .create_publication_file(&destination.join(name))
                .map_err(|_| "package_publication_failed")?;
            let file = slot.insert(file);
            if !security.owns(file) {
                return Err("package_destination_private_required");
            }
            file.write_all(bytes)
                .and_then(|()| file.sync_all())
                .map_err(|_| "package_publication_failed")?;
        }
        check()
    })();

    if let Err(code) = result {
        let mut removed = true;
        for file in created.into_iter().rev().flatten() {
            removed &= delete_owned(&file);
        }
        return if removed && delete_owned(&directory) {
            Err(code)
        } else {
            Err("package_publication_cleanup_failed")
        };
    }

    let manifest = created
        .last()
        .and_then(Option::as_ref)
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
