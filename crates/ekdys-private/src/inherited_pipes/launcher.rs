//! The launcher owns the writer and transfers only the reader to its direct child.

use crate::files::PrivateSecurity;
use ekdys_core::encoding::encode_hex;
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_CONNECTED, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES,
        OPEN_EXISTING, PIPE_ACCESS_OUTBOUND,
    },
    System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_WAIT,
    },
};

/// Create a private pipe with a read-only, overlapped child endpoint and a
/// synchronous writer. The launcher must pass the reader only as the direct
/// child's standard input and close its writer to deliver EOF. A writer that
/// sends more than the pipe can buffer must arrange for the child to drain it.
pub fn input_pipe() -> io::Result<(OwnedHandle, File)> {
    let mut random = [0; 16];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| io::Error::other("pipe name generation failed"))?;
    let name: Vec<u16> = format!(r"\\.\pipe\app.ekdys.input.{}", encode_hex(&random))
        .encode_utf16()
        .chain([0])
        .collect();

    let security = PrivateSecurity::current_user()?;
    let writer = security.with_attributes(0, |attributes| {
        owned(unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                0,
                0,
                attributes,
            )
        })
    })?;
    // CreateFile connects the only instance before the writer or reader is exposed.
    let reader = owned(unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | FILE_READ_ATTRIBUTES,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            null_mut(),
        )
    })?;
    if unsafe { ConnectNamedPipe(writer.as_raw_handle(), null_mut()) } == 0 {
        let error = io::Error::last_os_error();
        // The open client handle already connected the sole instance.
        if error.raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32) {
            return Err(error);
        }
    }
    Ok((reader, File::from(writer)))
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}
