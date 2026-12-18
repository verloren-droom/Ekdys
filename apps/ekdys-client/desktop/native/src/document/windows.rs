use super::*;
use ekdys_private::files::{
    PrivateSecurity, delete_owned, has_single_link, local_ntfs_path, open_directory, rename_owned,
};
use std::{
    fs::Metadata,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Component, Prefix},
    ptr,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, ReplaceFileW,
};

fn local_path(target: &Path) -> bool {
    let mut parts = target.components();
    matches!(parts.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && parts.next() == Some(Component::RootDir)
        && parts.all(|part| matches!(part, Component::Normal(name) if !name.as_encoded_bytes().contains(&b':')))
}

pub(super) fn can_replace(path: &Path, file: &File, metadata: &Metadata) -> bool {
    local_path(path)
        && !metadata.permissions().readonly()
        && has_single_link(file)
        && local_ntfs_path(file).is_ok()
}

// Keep competing writers out while allowing the OS to replace the entry.
// ReplaceFileW preserves the original DACL and named streams.
pub(super) fn replace(
    candidate: &Path,
    target: &Path,
    data: &[u8],
    expected: &str,
) -> Result<(), &'static str> {
    if !local_path(target) {
        return Err(UNAVAILABLE);
    }
    let _directory =
        open_directory(target.parent().ok_or(UNAVAILABLE)?, false).map_err(|_| UNAVAILABLE)?;
    let original = File::options()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(target)
        .map_err(|_| CHANGED)?;
    let metadata = original.metadata().map_err(|_| CHANGED)?;
    if !metadata.is_file()
        || ekdys_private::files::is_reparse_point(&metadata)
        || !can_replace(target, &original, &metadata)
    {
        return Err(CHANGED);
    }
    let mut file = PrivateSecurity::current_user()
        .and_then(|security| security.create_publication_file(candidate))
        .map_err(|_| UNAVAILABLE)?;
    let prepared = file
        .write_all(data)
        .and_then(|()| file.sync_all())
        .and_then(|()| file_identity(&file))
        .map_err(|_| UNAVAILABLE)
        .and_then(|id| check_revision(target, expected).map(|()| id));
    let identity = prepared.inspect_err(|_| {
        delete_owned(&file);
    })?;
    drop(file);
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let destination = wide(target);
    let staged = wide(candidate);
    // SAFETY: Both terminated names refer to paths already opened above.
    #[allow(unsafe_code)]
    let result = unsafe {
        ReplaceFileW(
            destination.as_ptr(),
            staged.as_ptr(),
            ptr::null(),
            0,
            ptr::null(),
            ptr::null(),
        )
    };
    if result == 0 {
        if let Ok((pending, _)) = open_public(candidate)
            && file_identity(&pending).ok() == Some(identity)
        {
            let _ = std::fs::remove_file(candidate);
        }
        return Err(UNKNOWN);
    }
    Ok(())
}

pub(super) fn publish(
    candidate: &Path,
    target: &Path,
    write: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    if !local_path(target) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = PrivateSecurity::current_user()?.create_publication_file(candidate)?;
    let result = write(&file).and_then(|()| rename_owned(&file, target, false));
    if result.is_err() && !delete_owned(&file) {
        return Err(io::Error::last_os_error());
    }
    result
}
