//! Deadline-aware, single-owner I/O for inherited Win32 byte-pipe endpoints.
use std::{
    cell::Cell,
    io,
    marker::PhantomData,
    mem::size_of_val,
    os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    time::Instant,
};

use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_ACCESS_INFORMATION, FILE_MODE_INFORMATION, FILE_PIPE_BYTE_STREAM_TYPE,
        FILE_PIPE_CLIENT_END, FILE_PIPE_CONNECTED_STATE, FILE_PIPE_INFORMATION,
        FILE_PIPE_LOCAL_INFORMATION, FILE_PIPE_QUEUE_OPERATION, FILE_SYNCHRONOUS_IO_ALERT,
        FILE_SYNCHRONOUS_IO_NONALERT, FileAccessInformation, FileModeInformation,
        FilePipeInformation, FilePipeLocalInformation, NtQueryInformationFile,
    },
    Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation},
    Win32::{
        Foundation::{
            ERROR_BROKEN_PIPE, ERROR_HANDLE_EOF, ERROR_IO_PENDING, ERROR_NO_DATA,
            ERROR_PIPE_NOT_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
        },
        Storage::FileSystem::{
            FILE_READ_DATA, FILE_TYPE_PIPE, FILE_WRITE_DATA, GetFileType, ReadFile, WriteFile,
        },
        System::{
            Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
            IO::{
                CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, IO_STATUS_BLOCK, OVERLAPPED,
            },
            Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe},
            Threading::{CreateEventW, GetCurrentProcess, INFINITE, PROCESS_BASIC_INFORMATION},
        },
    },
};

pub struct InheritedPipes {
    input: OwnedHandle,
    output: OwnedHandle,
    event: OwnedHandle,
    _serial: PhantomData<Cell<()>>,
}

fn std_pipe(id: u32, direction: u32) -> io::Result<(OwnedHandle, u32)> {
    // The process owns its standard handles and keeps them open. Duplicate the
    // borrow so that this adapter controls the lifetime of all its own handles.
    let handle = unsafe { GetStdHandle(id) };
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(invalid());
    }
    let owned = unsafe { BorrowedHandle::borrow_raw(handle) }.try_clone_to_owned()?;
    let handle = owned.as_raw_handle();
    let mut server = 0;
    let mut status = IO_STATUS_BLOCK::default();
    let mut mode = FILE_MODE_INFORMATION::default();
    let mut access = FILE_ACCESS_INFORMATION::default();
    let mut pipe = FILE_PIPE_LOCAL_INFORMATION::default();
    let mut read_mode = FILE_PIPE_INFORMATION::default();
    // These metadata queries do not consume any pipe data. Mode and access
    // describe the opened handle, so synchronous or duplex handles never start I/O.
    let admitted = unsafe {
        GetFileType(handle) == FILE_TYPE_PIPE
            && NtQueryInformationFile(
                handle,
                &mut status,
                (&mut pipe as *mut FILE_PIPE_LOCAL_INFORMATION).cast(),
                size_of_val(&pipe) as u32,
                FilePipeLocalInformation,
            ) == 0
            && pipe.NamedPipeEnd == FILE_PIPE_CLIENT_END
            && pipe.NamedPipeType == FILE_PIPE_BYTE_STREAM_TYPE
            && pipe.NamedPipeState == FILE_PIPE_CONNECTED_STATE
            && GetNamedPipeServerProcessId(handle, &mut server) != 0
            && NtQueryInformationFile(
                handle,
                &mut status,
                (&mut mode as *mut FILE_MODE_INFORMATION).cast(),
                size_of_val(&mode) as u32,
                FileModeInformation,
            ) == 0
            && mode.Mode & (FILE_SYNCHRONOUS_IO_ALERT | FILE_SYNCHRONOUS_IO_NONALERT) == 0
            && NtQueryInformationFile(
                handle,
                &mut status,
                (&mut access as *mut FILE_ACCESS_INFORMATION).cast(),
                size_of_val(&access) as u32,
                FileAccessInformation,
            ) == 0
            && access.AccessFlags & (FILE_READ_DATA | FILE_WRITE_DATA) == direction
            && NtQueryInformationFile(
                handle,
                &mut status,
                (&mut read_mode as *mut FILE_PIPE_INFORMATION).cast(),
                size_of_val(&read_mode) as u32,
                FilePipeInformation,
            ) == 0
            && read_mode.CompletionMode == FILE_PIPE_QUEUE_OPERATION
    };
    if !admitted || server == 0 {
        return Err(invalid());
    }
    Ok((owned, server))
}

impl InheritedPipes {
    pub fn stdio() -> io::Result<Self> {
        let (input, input_owner) = std_pipe(STD_INPUT_HANDLE, FILE_READ_DATA)?;
        let (output, output_owner) = std_pipe(STD_OUTPUT_HANDLE, FILE_WRITE_DATA)?;
        let mut process = PROCESS_BASIC_INFORMATION::default();
        // The only supported peer is the direct launcher that created both endpoints.
        let queried = unsafe {
            NtQueryInformationProcess(
                GetCurrentProcess(),
                ProcessBasicInformation,
                (&mut process as *mut PROCESS_BASIC_INFORMATION).cast(),
                size_of_val(&process) as u32,
                null_mut(),
            )
        };
        if queried != 0
            || input_owner != output_owner
            || input_owner as usize != process.InheritedFromUniqueProcessId
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // A non-inheritable, manual-reset event belongs to this serial channel.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            input,
            output,
            event: unsafe { OwnedHandle::from_raw_handle(event) },
            _serial: PhantomData,
        })
    }

    pub fn read(&self, bytes: &mut [u8], deadline: Option<Instant>) -> io::Result<usize> {
        let handle = self.input.as_raw_handle();
        let length = bytes.len().min(u32::MAX as usize) as u32;
        let result = self.transfer(handle, deadline, |count, operation| {
            // The buffer stays borrowed through completion or cancellation.
            unsafe { ReadFile(handle, bytes.as_mut_ptr(), length, count, operation) }
        });
        match result {
            Err(error)
                if matches!(
                    error.raw_os_error().map(|code| code as u32),
                    Some(
                        ERROR_BROKEN_PIPE
                            | ERROR_HANDLE_EOF
                            | ERROR_NO_DATA
                            | ERROR_PIPE_NOT_CONNECTED
                    )
                ) =>
            {
                Ok(0)
            }
            result => result,
        }
    }

    pub fn write(&self, bytes: &[u8], deadline: Instant) -> io::Result<usize> {
        let handle = self.output.as_raw_handle();
        let length = bytes.len().min(u32::MAX as usize) as u32;
        self.transfer(handle, Some(deadline), |count, operation| {
            // The buffer stays borrowed through completion or cancellation.
            unsafe { WriteFile(handle, bytes.as_ptr(), length, count, operation) }
        })
    }

    pub fn input_is_idle(&self) -> bool {
        let mut available = 0;
        // Identify queued bytes or a lost owner without reading either endpoint.
        let connected = unsafe {
            PeekNamedPipe(
                self.input.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        };
        connected != 0 && available == 0
    }

    fn transfer(
        &self,
        handle: HANDLE,
        deadline: Option<Instant>,
        start: impl FnOnce(&mut u32, &mut OVERLAPPED) -> i32,
    ) -> io::Result<usize> {
        check_deadline(deadline)?;
        let mut operation = OVERLAPPED {
            hEvent: self.event.as_raw_handle(),
            ..OVERLAPPED::default()
        };
        let mut count = 0;
        if start(&mut count, &mut operation) != 0 {
            check_deadline(deadline)?;
            return Ok(count as usize);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(error);
        }
        let timeout = deadline.map_or(INFINITE, |deadline| {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let milliseconds = remaining.as_millis()
                + u128::from(!remaining.subsec_nanos().is_multiple_of(1_000_000));
            milliseconds.min(u128::from(INFINITE - 1)) as u32
        });
        // The handle, operation, event and borrowed data remain live through completion.
        if unsafe { GetOverlappedResultEx(handle, &operation, &mut count, timeout, 0) } == 0 {
            let error = io::Error::last_os_error();
            // A timeout reports only that the wait ended. Cancel the exact I/O
            // and await its terminal state before releasing the stack and data.
            unsafe {
                CancelIoEx(handle, &operation);
                GetOverlappedResult(handle, &operation, &mut count, 1);
            }
            if error.raw_os_error() == Some(WAIT_TIMEOUT as i32) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            return Err(error);
        }
        check_deadline(deadline)?;
        Ok(count as usize)
    }
}

fn check_deadline(deadline: Option<Instant>) -> io::Result<()> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}
