//! Create-only package publication on private NTFS directories.

use super::PLUGIN_RESOURCES_FILE;
use ekdys_private::files::{FILE_FLAG_OPEN_REPARSE_POINT, PrivateSecurity};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::Write,
    mem::{offset_of, size_of},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS},
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
        FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, FileRenameInfo,
        GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, READ_CONTROL,
        SetFileInformationByHandle,
    },
};

fn open_directory(path: &Path, deletable: bool) -> Result<File, &'static str> {
    let path = path.components().as_path();
    let metadata = fs::symlink_metadata(path).map_err(|_| "package_unreadable")?;
    if !metadata.is_dir() || ekdys_private::files::is_reparse_point(&metadata) {
        return Err("package_directory_rejected");
    }
    let directory = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL | if deletable { DELETE } else { 0 })
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| "package_unreadable")?;
    let metadata = directory.metadata().map_err(|_| "package_unreadable")?;
    if !metadata.is_dir() || ekdys_private::files::is_reparse_point(&metadata) {
        return Err("package_directory_rejected");
    }
    Ok(directory)
}

fn require_ntfs(directory: &File) -> Result<(), &'static str> {
    let mut filesystem = [0u16; 32];
    if unsafe {
        GetVolumeInformationByHandleW(
            directory.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    } == 0
    {
        return Err("package_destination_filesystem_unsupported");
    }
    if filesystem[..5] != [b'N'.into(), b'T'.into(), b'F'.into(), b'S'.into(), 0] {
        return Err("package_destination_filesystem_unsupported");
    }
    Ok(())
}

fn local_path(directory: &File) -> Result<PathBuf, &'static str> {
    // The resolved path comes from the exact handle whose ACL was checked.
    let read_path = |path: &mut [u16]| unsafe {
        GetFinalPathNameByHandleW(
            directory.as_raw_handle(),
            path.as_mut_ptr(),
            path.len() as u32,
            0,
        ) as usize
    };
    let mut short = [0u16; 260];
    let len = read_path(&mut short);
    let mut long;
    let path = if len < short.len() {
        &short[..len]
    } else if len <= 32768 {
        long = vec![0; len];
        let written = read_path(&mut long);
        long.get(..written)
            .filter(|path| !path.is_empty() && path.len() < long.len())
            .ok_or("package_destination_invalid")?
    } else {
        return Err("package_destination_invalid");
    };
    let path = PathBuf::from(OsString::from_wide(path));
    if !matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::VerbatimDisk(_)))
    {
        return Err("package_destination_filesystem_unsupported");
    }
    Ok(path)
}

fn delete_owned(file: &File) -> bool {
    // The adapter holds the DELETE handle for exactly the object it created.
    // A directory disposition only succeeds once all its children are gone.
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        ) != 0
    }
}

fn commit_manifest(manifest: &File, destination: &Path) -> Result<(), &'static str> {
    let name: Vec<_> = destination.as_os_str().encode_wide().chain([0]).collect();
    const NAME_OFFSET: usize = offset_of!(FILE_RENAME_INFO, FileName);
    let name_bytes = name.len() * size_of::<u16>();
    let size = (NAME_OFFSET + name_bytes).max(size_of::<FILE_RENAME_INFO>());
    let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // The aligned buffer is zeroed, including ReplaceIfExists and RootDirectory.
    // FileNameLength excludes the terminator. The already-owned DELETE handle
    // identifies the source without reopening a candidate by its pathname.
    let moved = unsafe {
        (*info).FileNameLength = (name_bytes - size_of::<u16>()) as u32;
        storage
            .as_mut_ptr()
            .cast::<u8>()
            .add(NAME_OFFSET)
            .cast::<u16>()
            .copy_from_nonoverlapping(name.as_ptr(), name.len());
        SetFileInformationByHandle(
            manifest.as_raw_handle(),
            FileRenameInfo,
            info.cast(),
            size as u32,
        )
    };
    if moved == 0 {
        return Err("package_publication_unknown");
    }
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
    require_ntfs(&parent)?;
    let destination = local_path(&parent)?.join(name);
    check()?;

    if let Err(error) = security.create_directory(&destination) {
        return Err(
            if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_ALREADY_EXISTS) | Some(ERROR_FILE_EXISTS)
            ) {
                "package_destination_exists"
            } else {
                "package_publication_failed"
            },
        );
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
    commit_manifest(manifest, &destination.join(crate::PLUGIN_MANIFEST_FILE))?;
    check().map_err(|_| "package_publication_unknown")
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
