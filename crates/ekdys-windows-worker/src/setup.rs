//! Provision only the worker's public executable during a per-user installation.
use super::isolation::{ContainerSid, WORKER_PROFILE};
use std::{
    fs::OpenOptions,
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_SUCCESS, LocalFree},
    Security::{
        Authorization::{
            EXPLICIT_ACCESS_W, GetSecurityInfo, SE_FILE_OBJECT, SET_ACCESS, SetEntriesInAclW,
            SetSecurityInfo, TRUSTEE_IS_SID, TRUSTEE_W,
        },
        DACL_SECURITY_INFORMATION, FreeSid,
        Isolation::CreateAppContainerProfile,
        NO_INHERITANCE,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, GetFileInformationByHandle, READ_CONTROL, WRITE_DAC,
    },
};

struct LocalMemory(*mut std::ffi::c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // The security descriptor and replacement ACL are LocalAlloc results.
        unsafe { LocalFree(self.0) };
    }
}

fn register_profile() -> io::Result<()> {
    let name: Vec<_> = WORKER_PROFILE.encode_utf16().chain([0]).collect();
    let mut sid = null_mut();
    // The OS retains the zero-capability profile. Its returned SID is a
    // separate allocation owned for this call only.
    let status = unsafe {
        CreateAppContainerProfile(
            name.as_ptr(),
            name.as_ptr(),
            name.as_ptr(),
            std::ptr::null(),
            0,
            &mut sid,
        )
    };
    if !sid.is_null() {
        unsafe { FreeSid(sid) };
    }
    const ALREADY_EXISTS: i32 = (0x8007_0000 | ERROR_ALREADY_EXISTS) as i32;
    if status >= 0 || status == ALREADY_EXISTS {
        return Ok(());
    }
    Err(io::Error::other("worker_profile_unavailable"))
}

/// Grant the fixed worker identity read/execute on a single installed image.
/// The caller selects the trusted package directory. No other path or identity
/// is granted access and the operation does not read or execute plugin code.
pub fn prepare_worker_image(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || path.file_name().and_then(|name| name.to_str()) != Some("ekdys-worker.exe")
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let image = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let handle = image.as_raw_handle();
    let mut attributes = BY_HANDLE_FILE_INFORMATION::default();
    // Verify the same open file to which the permission change would apply.
    if unsafe { GetFileInformationByHandle(handle, &mut attributes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if attributes.nNumberOfLinks != 1
        || attributes.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
            != 0
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    register_profile()?;
    let sid = ContainerSid::worker().ok_or(io::ErrorKind::PermissionDenied)?;
    let mut current = null_mut();
    let mut descriptor = null_mut();
    // The returned ACL is borrowed from the LocalFree-owned descriptor.
    let result = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut current,
            null_mut(),
            &mut descriptor,
        )
    };
    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    let _descriptor = LocalMemory(descriptor);
    if current.is_null() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
        grfAccessMode: SET_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            TrusteeForm: TRUSTEE_IS_SID,
            ptstrName: sid.0.cast(),
            ..Default::default()
        },
    };
    let mut prepared = null_mut();
    // With TRUSTEE_IS_SID, Win32 reads the live binary SID through ptstrName.
    let result = unsafe { SetEntriesInAclW(1, &entry, current, &mut prepared) };
    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    let _prepared = LocalMemory(prepared.cast());
    if prepared.is_null() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // This changes only the DACL of the open worker image, preserving inherited
    // and unrelated principals' access. There are no child paths to propagate to.
    let result = unsafe {
        SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            prepared,
            null_mut(),
        )
    };
    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    Ok(())
}
