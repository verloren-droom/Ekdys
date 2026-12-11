//! The launcher retains the server endpoint and transfers the client endpoint.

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
    Foundation::{ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES,
        OPEN_EXISTING, PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND,
    },
    System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_WAIT,
    },
};

/// Create a private pipe with a read-only, overlapped child endpoint and a
/// synchronous writer. The launcher must pass the reader only as the direct
/// child's standard input. For EOF-terminated commands, retain the writer
/// through peer validation and data delivery. File::sync_all waits until the
/// child consumes the buffered data. Supervise and reap the child while
/// submitting and draining input so a stalled child cannot strand the writer.
pub fn input_pipe() -> io::Result<(OwnedHandle, File)> {
    pipe(true)
}

/// The child inherits the overlapped writer as stdout. The launcher owns
/// the reader and must drain it while the child sends a response.
pub fn output_pipe() -> io::Result<(OwnedHandle, File)> {
    pipe(false)
}

fn pipe(child_reads: bool) -> io::Result<(OwnedHandle, File)> {
    const BUFFER_BYTES: u32 = 4096;
    let (direction, access, outbound, inbound) = if child_reads {
        (PIPE_ACCESS_OUTBOUND, GENERIC_READ, BUFFER_BYTES, 0)
    } else {
        (PIPE_ACCESS_INBOUND, GENERIC_WRITE, 0, BUFFER_BYTES)
    };
    let mut random = [0; 16];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| io::Error::other("pipe name generation failed"))?;
    let name: Vec<u16> = format!(r"\\.\pipe\app.ekdys.channel.{}", encode_hex(&random))
        .encode_utf16()
        .chain([0])
        .collect();

    let security = PrivateSecurity::current_user()?;
    let server = security.with_attributes(0, |attributes| {
        owned(unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                direction | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                outbound,
                inbound,
                0,
                attributes,
            )
        })
    })?;
    // CreateFile connects the only instance before either endpoint is exposed.
    let client = owned(unsafe {
        CreateFileW(
            name.as_ptr(),
            access | FILE_READ_ATTRIBUTES,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            null_mut(),
        )
    })?;
    if unsafe { ConnectNamedPipe(server.as_raw_handle(), null_mut()) } == 0 {
        let error = io::Error::last_os_error();
        // The open client handle already connected the sole instance.
        if error.raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32) {
            return Err(error);
        }
    }
    Ok((client, File::from(server)))
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}
