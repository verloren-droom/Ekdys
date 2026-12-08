use std::{io, ptr::null_mut};
use windows_sys::{
    Win32::{
        System::{Com::CoTaskMemFree, SystemInformation::GetWindowsDirectoryW},
        UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
    },
    core::PWSTR,
};

struct KnownFolder(PWSTR);

impl Drop for KnownFolder {
    fn drop(&mut self) {
        // SHGetKnownFolderPath allocates its result with the COM allocator.
        unsafe { CoTaskMemFree(self.0.cast()) };
    }
}

/// Build a fresh UTF-16 environment containing only the two OS paths needed
/// by AppContainer startup and the Windows loader. The parent can itself run
/// with an empty environment, so read neither value from its environment.
pub(super) fn worker_environment() -> io::Result<Vec<u16>> {
    let mut path = null_mut();
    // A null token selects the current Windows user. The output is owned
    // independently of the caller's environment.
    let status = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut path) };
    if status < 0 || path.is_null() {
        return Err(io::Error::other("worker_local_app_data_unavailable"));
    }
    let local = KnownFolder(path);
    let mut environment: Vec<u16> = "LOCALAPPDATA=".encode_utf16().collect();
    for index in 0..32_767 {
        // The Win32 result is NUL-terminated. Stop reading at its terminator,
        // and reject a path exceeding the Windows Unicode path limit.
        let character = unsafe { *local.0.add(index) };
        environment.push(character);
        if character == 0 {
            break;
        }
    }
    if environment.last() != Some(&0) || environment.len() == "LOCALAPPDATA=".len() + 1 {
        return Err(io::Error::other("worker_local_app_data_unavailable"));
    }

    let mut windows = [0u16; 260];
    // The fixed writable buffer belongs only to this call.
    let size = unsafe { GetWindowsDirectoryW(windows.as_mut_ptr(), windows.len() as u32) };
    if size == 0 || size as usize >= windows.len() {
        return Err(io::Error::last_os_error());
    }
    environment.extend("SystemRoot=".encode_utf16());
    environment.extend_from_slice(&windows[..size as usize]);
    environment.extend([0, 0]);
    Ok(environment)
}
