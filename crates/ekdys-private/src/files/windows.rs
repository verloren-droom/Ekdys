use std::{
    ffi::{OsString, c_void},
    fs::{self, File, OpenOptions},
    io,
    mem::{offset_of, size_of},
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null_mut, read_unaligned},
};
use windows_sys::Win32::{
    Foundation::{ERROR_SHARING_VIOLATION, HANDLE, INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_REVISION, ACL_SIZE_INFORMATION,
        AclSizeInformation, AddAccessAllowedAceEx,
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
        CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation,
        GetTokenInformation, INHERIT_ONLY_ACE, INHERITED_ACE, InitializeAcl,
        InitializeSecurityDescriptor, IsWellKnownSid, OBJECT_INHERIT_ACE,
        OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SetSecurityDescriptorDacl, SetSecurityDescriptorOwner, TOKEN_QUERY, TOKEN_USER, TokenUser,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateDirectoryW, CreateFileW, DELETE,
        FILE_ADD_FILE, FILE_ALL_ACCESS, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
        FileDispositionInfo, FileRenameInfo, GetDiskFreeSpaceExW, GetFileInformationByHandle,
        GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, OPEN_ALWAYS, READ_CONTROL,
        SetFileInformationByHandle,
    },
    System::{
        SystemServices::{ACCESS_ALLOWED_ACE_TYPE, SECURITY_DESCRIPTOR_REVISION},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

/// Owns the token user information, including storage for its SID.
pub struct PrivateSecurity(Vec<usize>);

impl PrivateSecurity {
    pub fn current_user() -> io::Result<Self> {
        let mut token: HANDLE = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // OpenProcessToken transferred ownership of a valid handle.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut required = 0;
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                null_mut(),
                0,
                &mut required,
            )
        };
        if required < size_of::<TOKEN_USER>() as u32 || required > 128 {
            return Err(io::Error::other("invalid Windows user token size"));
        }
        let mut token_buffer = vec![0usize; (required as usize).div_ceil(size_of::<usize>())];
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                token_buffer.as_mut_ptr().cast(),
                required,
                &mut required,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let security = Self(token_buffer);
        if security.sid().is_null() {
            return Err(io::Error::other("missing Windows user SID"));
        }
        Ok(security)
    }

    fn sid(&self) -> PSID {
        // GetTokenInformation wrote a TOKEN_USER and its SID into this buffer.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    /// Create a directory with an explicit owner and private ACL.
    pub fn create_directory(&self, path: &std::path::Path) -> io::Result<()> {
        let path = wide_path(path)?;
        self.with_attributes(OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE, |attributes| {
            if unsafe { CreateDirectoryW(path.as_ptr(), attributes) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })
    }

    /// Exclusively create a file with a handle that can delete the owned candidate.
    pub fn create_publication_file(&self, path: &std::path::Path) -> io::Result<File> {
        self.create_new_file(
            path,
            FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | READ_CONTROL | DELETE,
            FILE_SHARE_READ | FILE_SHARE_DELETE,
            FILE_FLAG_OPEN_REPARSE_POINT,
        )
    }

    /// No sharing or inherited access. The OS also removes the file on process exit.
    pub fn temporary_file(&self, path: &Path) -> io::Result<File> {
        self.create_new_file(
            path,
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
            0,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_DELETE_ON_CLOSE,
        )
    }

    fn create_new_file(
        &self,
        path: &Path,
        access: u32,
        share: u32,
        flags: u32,
    ) -> io::Result<File> {
        let path = wide_path(path)?;
        self.with_attributes(0, |attributes| {
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    access,
                    share,
                    attributes,
                    CREATE_NEW,
                    flags,
                    null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            // CreateFileW succeeded and the caller owns the handle.
            Ok(unsafe { File::from_raw_handle(handle) })
        })
    }

    /// Open a permanent zero-byte lease with read sharing only. The explicit
    /// security descriptor applies only if the lock name needs creation.
    pub fn open_lease_file(&self, path: &Path) -> io::Result<File> {
        let path = wide_path(path)?;
        self.with_attributes(0, |attributes| {
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    FILE_GENERIC_READ,
                    FILE_SHARE_READ,
                    attributes,
                    OPEN_ALWAYS,
                    FILE_FLAG_OPEN_REPARSE_POINT,
                    null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let file = unsafe { File::from_raw_handle(handle) };
            let metadata = file.metadata()?;
            if !metadata.is_file()
                || metadata.len() != 0
                || super::is_reparse_point(&metadata)
                || !self.owns(&file)
                || !has_single_link(&file)
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(file)
        })
    }

    pub(crate) fn with_attributes<T>(
        &self,
        inheritance: u32,
        create: impl FnOnce(&SECURITY_ATTRIBUTES) -> io::Result<T>,
    ) -> io::Result<T> {
        // Space for an ACL header and one access ACE with a maximum-length SID.
        let mut acl_storage = [0u32; 32];
        let acl = acl_storage.as_mut_ptr().cast::<ACL>();
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        let raw = (&raw mut descriptor).cast();
        // Keeping all three buffers in scope lets Windows borrow the absolute
        // descriptor only for the creation call. Explicit ownership also works
        // for tokens whose default owner is the Administrators group.
        if unsafe {
            InitializeAcl(acl, size_of::<[u32; 32]>() as u32, ACL_REVISION) == 0
                || AddAccessAllowedAceEx(
                    acl,
                    ACL_REVISION,
                    inheritance,
                    FILE_ALL_ACCESS,
                    self.sid(),
                ) == 0
                || InitializeSecurityDescriptor(raw, SECURITY_DESCRIPTOR_REVISION) == 0
                || SetSecurityDescriptorOwner(raw, self.sid(), 0) == 0
                || SetSecurityDescriptorDacl(raw, 1, acl, 0) == 0
        } {
            return Err(io::Error::last_os_error());
        }
        use windows_sys::Win32::Security::{SE_DACL_PROTECTED, SetSecurityDescriptorControl};
        if unsafe { SetSecurityDescriptorControl(raw, SE_DACL_PROTECTED, SE_DACL_PROTECTED) } == 0 {
            return Err(io::Error::last_os_error());
        }
        create(&SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: raw,
            bInheritHandle: 0,
        })
    }

    /// Check the owner and discretionary ACL of the same open object.
    pub fn owns(&self, file: &File) -> bool {
        self.owns_handle(file)
    }

    pub(crate) fn owns_handle(&self, file: &impl AsRawHandle) -> bool {
        let mut owner: *mut core::ffi::c_void = null_mut();
        let mut dacl: *mut ACL = null_mut();
        let mut descriptor: *mut core::ffi::c_void = null_mut();
        const SECURITY: u32 = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                SECURITY,
                &mut owner,
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut descriptor,
            )
        };
        struct Descriptor(*mut c_void);
        impl Drop for Descriptor {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { LocalFree(self.0) };
                }
            }
        }
        let _descriptor = Descriptor(descriptor);
        if status != 0
            || owner.is_null()
            || dacl.is_null()
            || unsafe { EqualSid(owner, self.sid()) } == 0
        {
            return false;
        }
        let mut size = ACL_SIZE_INFORMATION::default();
        if unsafe {
            GetAclInformation(
                dacl,
                (&mut size as *mut ACL_SIZE_INFORMATION).cast(),
                size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        } == 0
        {
            return false;
        }
        for index in 0..size.AceCount {
            let mut raw = null_mut();
            if unsafe { GetAce(dacl, index, &mut raw) } == 0 || raw.is_null() {
                return false;
            }
            let header = unsafe { read_unaligned(raw.cast::<ACE_HEADER>()) };
            if header.AceType != ACCESS_ALLOWED_ACE_TYPE as u8
                || u32::from(header.AceFlags)
                    & !(OBJECT_INHERIT_ACE
                        | CONTAINER_INHERIT_ACE
                        | INHERITED_ACE
                        | INHERIT_ONLY_ACE)
                    != 0
                || (header.AceSize as usize) < size_of::<ACCESS_ALLOWED_ACE>()
            {
                return false;
            }
            const SID_OFFSET: usize = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
            if usize::from(header.AceSize) < SID_OFFSET + 8 {
                return false;
            }
            // A SID begins with revision and sub-authority count, followed by six
            // authority bytes and exactly four bytes per sub-authority.
            let sid = unsafe { raw.cast::<u8>().add(SID_OFFSET) };
            let sub_authorities = unsafe { *sid.add(1) };
            if usize::from(header.AceSize) < SID_OFFSET + 8 + 4 * usize::from(sub_authorities) {
                return false;
            }
            let sid = sid.cast();
            if unsafe {
                EqualSid(sid, self.sid()) != 0
                    || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
                    || IsWellKnownSid(sid, WinLocalSystemSid) != 0
            } {
                continue;
            }
            return false;
        }
        true
    }
}

pub fn has_private_access(file: &File) -> bool {
    PrivateSecurity::current_user().is_ok_and(|security| security.owns(file))
}

pub fn file_identity(file: &File) -> io::Result<(u64, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((u64::from(info.dwVolumeSerialNumber), index))
}

pub fn has_single_link(file: &File) -> bool {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    (unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) }) != 0
        && information.nNumberOfLinks == 1
}

fn wide_path(path: &std::path::Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut path: Vec<_> = path.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    path.push(0);
    Ok(path)
}

/// Borrow a controller-selected local file without creating or truncating it.
/// Keep its directory entry and contents stable against other writers.
pub fn open_local_file(path: &Path, writable: bool) -> io::Result<File> {
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        || parts.next() != Some(Component::RootDir)
        || parts.any(|part| !matches!(part, Component::Normal(name) if !name.as_encoded_bytes().contains(&b':')))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = File::options()
        .read(true)
        .write(writable)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || super::is_reparse_point(&metadata) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    local_ntfs_path(&file)?;
    Ok(file)
}

pub fn open_directory(path: &Path, deletable: bool) -> io::Result<File> {
    open_directory_with_access(
        path,
        if deletable { DELETE } else { 0 },
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )
}

/// Nonblocking Windows directory lease. Readers admit other readers, while an
/// exclusive owner admits only the DELETE access used to retire the directory.
pub fn open_directory_lease(path: &Path, exclusive: bool) -> io::Result<File> {
    let (access, share) = if exclusive {
        (FILE_ADD_FILE, FILE_SHARE_DELETE)
    } else {
        (FILE_LIST_DIRECTORY, FILE_SHARE_READ)
    };
    open_directory_with_access(path, access, share).map_err(|error| {
        if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) {
            io::ErrorKind::WouldBlock.into()
        } else {
            error
        }
    })
}

fn open_directory_with_access(path: &Path, access: u32, share: u32) -> io::Result<File> {
    let path = path.components().as_path();
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || super::is_reparse_point(&metadata) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let directory = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL | access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = directory.metadata()?;
    if !metadata.is_dir() || super::is_reparse_point(&metadata) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(directory)
}

fn require_ntfs(directory: &File) -> io::Result<()> {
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
        return Err(io::ErrorKind::Unsupported.into());
    }
    if filesystem[..5] != [b'N'.into(), b'T'.into(), b'F'.into(), b'S'.into(), 0] {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(())
}

pub fn local_ntfs_path(directory: &File) -> io::Result<PathBuf> {
    require_ntfs(directory)?;
    resolved_path(directory)
}

/// Query the calling user's quota on the volume selected by the open handle.
pub fn available_bytes(file: &File) -> io::Result<u64> {
    let path = resolved_path(file)?;
    let directory = if file.metadata()?.is_dir() {
        path.as_path()
    } else {
        path.parent().ok_or(io::ErrorKind::InvalidInput)?
    };
    let path = wide_path(directory)?;
    let mut bytes = 0;
    // The terminated path and the u64 output remain live throughout this call.
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut bytes, null_mut(), null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

fn resolved_path(directory: &File) -> io::Result<PathBuf> {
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
            .ok_or(io::ErrorKind::InvalidData)?
    } else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let path = PathBuf::from(OsString::from_wide(path));
    if !matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::VerbatimDisk(_)))
    {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(path)
}

pub fn delete_owned(file: &File) -> bool {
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

/// Open a fixed private file for retirement, excluding writers and renames.
pub fn remove_private_file(path: &Path, security: &PrivateSecurity) -> io::Result<()> {
    remove_selected_file(path, security, None)
}

/// Remove only the same regular file that was created by this publication.
pub fn remove_selected_file(
    path: &Path,
    security: &PrivateSecurity,
    expected: Option<(u64, u64)>,
) -> io::Result<()> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | READ_CONTROL | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || super::is_reparse_point(&metadata)
        || !security.owns(&file)
        || !has_single_link(&file)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Some(expected) = expected
        && file_identity(&file)? != expected
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut permissions = metadata.permissions();
    if permissions.readonly() {
        #[allow(
            clippy::permissions_set_readonly_false,
            reason = "only changes the Windows file attribute"
        )]
        permissions.set_readonly(false);
        file.set_permissions(permissions)?;
    }
    if !delete_owned(&file) {
        let error = io::Error::last_os_error();
        if metadata.permissions().readonly() {
            file.set_permissions(metadata.permissions())?;
        }
        return Err(error);
    }
    Ok(())
}

/// Open one existing private regular file without following a reparse point.
/// Read sharing permits observers, while denying writers and replacement for
/// the lifetime of the returned handle.
pub fn open_private_file(path: &Path, security: &PrivateSecurity) -> io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || super::is_reparse_point(&metadata)
        || !security.owns(&file)
        || !has_single_link(&file)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

pub fn rename_owned(file: &File, destination: &Path, replace: bool) -> io::Result<()> {
    rename(file, destination, FileRenameInfo, u32::from(replace))
}

// A record keeps the old handle alive until the new contents are verified.
pub(crate) fn replace_open_record(file: &File, destination: &Path) -> io::Result<()> {
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_RENAME_POSIX_SEMANTICS, FILE_RENAME_REPLACE_IF_EXISTS,
    };
    use windows_sys::Win32::Storage::FileSystem::FileRenameInfoEx;
    rename(
        file,
        destination,
        FileRenameInfoEx,
        FILE_RENAME_POSIX_SEMANTICS | FILE_RENAME_REPLACE_IF_EXISTS,
    )
}

fn rename(file: &File, destination: &Path, class: i32, flags: u32) -> io::Result<()> {
    let name = wide_path(destination)?;
    const NAME_OFFSET: usize = offset_of!(FILE_RENAME_INFO, FileName);
    let name_bytes = name.len() * size_of::<u16>();
    let size = (NAME_OFFSET + name_bytes).max(size_of::<FILE_RENAME_INFO>());
    let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // The aligned buffer starts zeroed, including RootDirectory.
    // FileNameLength excludes the terminator. The already-owned DELETE handle
    // identifies the source without reopening a candidate by its pathname.
    let moved = unsafe {
        (*info).Anonymous.Flags = flags;
        (*info).FileNameLength = (name_bytes - size_of::<u16>()) as u32;
        storage
            .as_mut_ptr()
            .cast::<u8>()
            .add(NAME_OFFSET)
            .cast::<u16>()
            .copy_from_nonoverlapping(name.as_ptr(), name.len());
        SetFileInformationByHandle(file.as_raw_handle(), class, info.cast(), size as u32)
    };
    if moved == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
