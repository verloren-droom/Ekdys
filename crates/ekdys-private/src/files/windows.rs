use std::{
    ffi::c_void,
    fs::File,
    io,
    mem::{offset_of, size_of},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null_mut, read_unaligned},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE, LocalFree},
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
        FILE_ALL_ACCESS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, GetFileInformationByHandle, READ_CONTROL,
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
        let path = wide_path(path)?;
        self.with_attributes(0, |attributes| {
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | READ_CONTROL | DELETE,
                    FILE_SHARE_READ | FILE_SHARE_DELETE,
                    attributes,
                    CREATE_NEW,
                    FILE_FLAG_OPEN_REPARSE_POINT,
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

    fn with_attributes<T>(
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
