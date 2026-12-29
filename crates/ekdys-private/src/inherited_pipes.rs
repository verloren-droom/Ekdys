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
        FILE_ACCESS_INFORMATION, FILE_INFORMATION_CLASS, FILE_MODE_INFORMATION,
        FILE_PIPE_BYTE_STREAM_TYPE, FILE_PIPE_CLIENT_END, FILE_PIPE_CONNECTED_STATE,
        FILE_PIPE_INFORMATION, FILE_PIPE_LOCAL_INFORMATION, FILE_PIPE_QUEUE_OPERATION,
        FILE_PIPE_REJECT_REMOTE_CLIENTS, FILE_SYNCHRONOUS_IO_ALERT, FILE_SYNCHRONOUS_IO_NONALERT,
        FileAccessInformation, FileModeInformation, FilePipeInformation, FilePipeLocalInformation,
        NtQueryInformationFile,
    },
    Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation},
    Win32::{
        Foundation::{
            ERROR_BROKEN_PIPE, ERROR_HANDLE_EOF, ERROR_IO_PENDING, ERROR_NO_DATA,
            ERROR_PIPE_NOT_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Storage::FileSystem::{
            FILE_READ_DATA, FILE_TYPE_PIPE, FILE_WRITE_DATA, GetFileType, ReadFile, WriteFile,
        },
        System::{
            Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
            IO::{CancelIoEx, GetOverlappedResult, IO_STATUS_BLOCK, OVERLAPPED},
            Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe},
            Threading::{
                CreateEventW, GetCurrentProcess, INFINITE, PROCESS_BASIC_INFORMATION, SetEvent,
                WaitForMultipleObjects, WaitForSingleObject,
            },
        },
    },
};

mod launcher;

pub use launcher::{input_pipe, output_pipe};

const MAX_OWNERS: usize = 3;

/// The worker keeps this token until its owned work has finished.
pub struct ExitSignal(OwnedHandle);

/// Held by the supervisor, which can only observe the worker's signal.
pub struct ExitNotification(OwnedHandle);

pub fn exit_notification() -> io::Result<(ExitNotification, ExitSignal)> {
    let event = event()?;
    let observer = event.try_clone()?;
    Ok((ExitNotification(observer), ExitSignal(event)))
}

impl Drop for ExitSignal {
    fn drop(&mut self) {
        // This uniquely held, non-inheritable event is valid for our lifetime.
        // A manual-reset signal remains visible until the observer closes it.
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }
}

pub struct InheritedInput {
    handle: OwnedHandle,
    event: OwnedHandle,
    _serial: PhantomData<Cell<()>>,
}

pub struct InheritedPipes {
    input: InheritedInput,
    output: OwnedHandle,
}

fn query_pipe<T: Default>(handle: HANDLE, class: FILE_INFORMATION_CLASS) -> Option<T> {
    let mut status = IO_STATUS_BLOCK::default();
    let mut value = T::default();
    // Only the fixed file information structures below are queried. These
    // metadata checks neither submit stream I/O nor consume pipe bytes.
    let queried = unsafe {
        NtQueryInformationFile(
            handle,
            &mut status,
            std::ptr::from_mut(&mut value).cast(),
            size_of_val(&value) as u32,
            class,
        )
    };
    (queried == 0).then_some(value)
}

fn connected_byte_client(pipe: &FILE_PIPE_LOCAL_INFORMATION) -> bool {
    pipe.NamedPipeEnd == FILE_PIPE_CLIENT_END
        && pipe.NamedPipeState == FILE_PIPE_CONNECTED_STATE
        // The type field also carries the independent remote-client policy.
        && pipe.NamedPipeType & !FILE_PIPE_REJECT_REMOTE_CLIENTS == FILE_PIPE_BYTE_STREAM_TYPE
}

enum PipeError {
    Required,
    Unavailable,
    EndpointQuery,
    Endpoint,
    Server,
    ModeQuery,
    Mode,
    AccessQuery,
    Direction,
    SettingsQuery,
    Completion,
    Parent,
}

impl PipeError {
    fn gui_code(self) -> &'static str {
        match self {
            Self::Required => "gui_private_pipes_required",
            Self::Unavailable => "gui_channel_failed",
            Self::EndpointQuery => "gui_pipe_endpoint_query_failed",
            Self::Endpoint => "gui_pipe_endpoint_invalid",
            Self::Server => "gui_pipe_server_unavailable",
            Self::ModeQuery => "gui_pipe_mode_query_failed",
            Self::Mode => "gui_pipe_mode_invalid",
            Self::AccessQuery => "gui_pipe_access_query_failed",
            Self::Direction => "gui_pipe_direction_invalid",
            Self::SettingsQuery => "gui_pipe_settings_query_failed",
            Self::Completion => "gui_pipe_completion_invalid",
            Self::Parent => "gui_pipe_parent_invalid",
        }
    }
}

fn std_pipe(id: u32, direction: u32) -> Result<OwnedHandle, PipeError> {
    // The process keeps its standard handles open. Our duplicate owns the I/O lifetime.
    let handle = unsafe { GetStdHandle(id) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(PipeError::Required);
    }
    let owned = unsafe { BorrowedHandle::borrow_raw(handle) }
        .try_clone_to_owned()
        .map_err(|_| PipeError::Unavailable)?;
    verify_pipe(&owned, direction)?;
    Ok(owned)
}

fn verify_pipe(owned: &OwnedHandle, direction: u32) -> Result<(), PipeError> {
    let handle = owned.as_raw_handle();
    if unsafe { GetFileType(handle) } != FILE_TYPE_PIPE {
        return Err(PipeError::Required);
    }
    let pipe = query_pipe::<FILE_PIPE_LOCAL_INFORMATION>(handle, FilePipeLocalInformation)
        .ok_or(PipeError::EndpointQuery)?;
    if !connected_byte_client(&pipe) {
        return Err(PipeError::Endpoint);
    }
    let mut server = 0;
    if unsafe { GetNamedPipeServerProcessId(handle, &mut server) } == 0 || server == 0 {
        return Err(PipeError::Server);
    }
    let mode = query_pipe::<FILE_MODE_INFORMATION>(handle, FileModeInformation)
        .ok_or(PipeError::ModeQuery)?;
    if mode.Mode & (FILE_SYNCHRONOUS_IO_ALERT | FILE_SYNCHRONOUS_IO_NONALERT) != 0 {
        return Err(PipeError::Mode);
    }
    let access = query_pipe::<FILE_ACCESS_INFORMATION>(handle, FileAccessInformation)
        .ok_or(PipeError::AccessQuery)?;
    if access.AccessFlags & (FILE_READ_DATA | FILE_WRITE_DATA) != direction {
        return Err(PipeError::Direction);
    }
    let read_mode = query_pipe::<FILE_PIPE_INFORMATION>(handle, FilePipeInformation)
        .ok_or(PipeError::SettingsQuery)?;
    if read_mode.CompletionMode != FILE_PIPE_QUEUE_OPERATION {
        return Err(PipeError::Completion);
    }
    require_parent(server)
}

fn require_parent(server: u32) -> Result<(), PipeError> {
    let mut process = PROCESS_BASIC_INFORMATION::default();
    // The only supported peer is the direct launcher that created the endpoint.
    let queried = unsafe {
        NtQueryInformationProcess(
            GetCurrentProcess(),
            ProcessBasicInformation,
            (&mut process as *mut PROCESS_BASIC_INFORMATION).cast(),
            size_of_val(&process) as u32,
            null_mut(),
        )
    };
    if queried != 0 || server as usize != process.InheritedFromUniqueProcessId {
        return Err(PipeError::Parent);
    }
    Ok(())
}

fn event() -> io::Result<OwnedHandle> {
    // Each serial channel or exit notification owns one non-inheritable event.
    let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

impl InheritedInput {
    pub fn stdin() -> io::Result<Self> {
        let handle = std_pipe(STD_INPUT_HANDLE, FILE_READ_DATA).map_err(|error| match error {
            PipeError::Unavailable => io::ErrorKind::NotConnected,
            _ => io::ErrorKind::InvalidInput,
        })?;
        let security = crate::files::PrivateSecurity::current_user()?;
        if !security.owns_handle(&handle) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Self::new(handle)
    }

    fn new(handle: OwnedHandle) -> io::Result<Self> {
        Ok(Self {
            handle,
            event: event()?,
            _serial: PhantomData,
        })
    }

    pub fn owner_exited(owners: &[&ExitNotification]) -> io::Result<bool> {
        if owners.is_empty() {
            return Ok(false);
        }
        Ok(matches!(wait(owners, None, 0)?, Completion::OwnerExited))
    }

    /// Wait without a polling interval or an input thread. A signalled owner
    /// takes priority over input completion. None means an owner ended.
    pub fn read_until_owner_exit(
        &self,
        bytes: &mut [u8],
        owners: &[&ExitNotification],
    ) -> io::Result<Option<usize>> {
        self.read(bytes, owners, None)
    }

    fn read(
        &self,
        bytes: &mut [u8],
        owners: &[&ExitNotification],
        deadline: Option<Instant>,
    ) -> io::Result<Option<usize>> {
        let handle = self.handle.as_raw_handle();
        let length = bytes.len().min(u32::MAX as usize) as u32;
        let result = self.transfer(handle, owners, deadline, |count, operation| {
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
                Ok(Some(0))
            }
            result => result,
        }
    }

    fn transfer(
        &self,
        handle: HANDLE,
        owners: &[&ExitNotification],
        deadline: Option<Instant>,
        start: impl FnOnce(&mut u32, &mut OVERLAPPED) -> i32,
    ) -> io::Result<Option<usize>> {
        check_deadline(deadline)?;
        if Self::owner_exited(owners)? {
            return Ok(None);
        }
        let event = self.event.as_raw_handle();
        // ReadFile and WriteFile reset the event when submitting overlapped I/O.
        let mut operation = OVERLAPPED {
            hEvent: event,
            ..OVERLAPPED::default()
        };
        let mut count = 0;
        if start(&mut count, &mut operation) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
            // Keep the operation, event and borrowed data live until the OS
            // has completed the exact request, even if an owner quits first.
            let completed = wait(owners, Some(event), timeout(deadline));
            match completed {
                Ok(Completion::Input) => {
                    if unsafe { GetOverlappedResult(handle, &operation, &mut count, 1) } == 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                result => {
                    let finished = unsafe {
                        CancelIoEx(handle, &operation);
                        GetOverlappedResult(handle, &operation, &mut count, 1)
                    };
                    return match result? {
                        Completion::OwnerExited => Ok(None),
                        // Cancellation can lose a race with completion. A
                        // resumable idle wait must not drop consumed bytes.
                        Completion::Timeout if finished != 0 => Ok(Some(count as usize)),
                        _ => Err(io::ErrorKind::TimedOut.into()),
                    };
                }
            }
        }
        if Self::owner_exited(owners)? {
            return Ok(None);
        }
        Ok(Some(count as usize))
    }
}

impl InheritedPipes {
    pub fn stdio() -> Result<Self, &'static str> {
        let input = std_pipe(STD_INPUT_HANDLE, FILE_READ_DATA).map_err(PipeError::gui_code)?;
        let output = std_pipe(STD_OUTPUT_HANDLE, FILE_WRITE_DATA).map_err(PipeError::gui_code)?;
        Ok(Self {
            input: InheritedInput::new(input).map_err(|_| "gui_channel_failed")?,
            output,
        })
    }

    /// Secret-bearing commands also require both pipe endpoints to have
    /// private access for the current user before exchanging any bytes.
    pub fn stdio_private() -> io::Result<Self> {
        let pipes = Self::stdio().map_err(io::Error::other)?;
        let security = crate::files::PrivateSecurity::current_user()?;
        if !security.owns_handle(&pipes.input.handle) || !security.owns_handle(&pipes.output) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(pipes)
    }

    pub fn read(&self, bytes: &mut [u8], deadline: Option<Instant>) -> io::Result<usize> {
        let count = self.read_idle(bytes, deadline)?;
        check_deadline(deadline)?;
        Ok(count)
    }

    /// Only for a wait between frames. Return every consumed prefix, even
    /// when an idle maintenance deadline elapsed during kernel completion.
    pub fn read_idle(&self, bytes: &mut [u8], deadline: Option<Instant>) -> io::Result<usize> {
        self.input
            .read(bytes, &[], deadline)
            .and_then(require_transfer)
    }

    pub fn write(&self, bytes: &[u8], deadline: Instant) -> io::Result<usize> {
        let handle = self.output.as_raw_handle();
        let length = bytes.len().min(u32::MAX as usize) as u32;
        let count = self
            .input
            .transfer(handle, &[], Some(deadline), |count, operation| {
                // The buffer stays borrowed through completion or cancellation.
                unsafe { WriteFile(handle, bytes.as_ptr(), length, count, operation) }
            })
            .and_then(require_transfer)?;
        check_deadline(Some(deadline))?;
        Ok(count)
    }

    /// The single writer can defer a progress sample instead of queuing a
    /// pending write when the controller is behind.
    pub fn output_has_space(&self, length: usize) -> bool {
        query_pipe::<FILE_PIPE_LOCAL_INFORMATION>(
            self.output.as_raw_handle(),
            FilePipeLocalInformation,
        )
        .is_some_and(|pipe| {
            connected_byte_client(&pipe) && pipe.WriteQuotaAvailable as usize >= length
        })
    }

    pub fn input_is_idle(&self) -> bool {
        let mut available = 0;
        // Identify queued bytes or a lost owner without reading either endpoint.
        let connected = unsafe {
            PeekNamedPipe(
                self.input.handle.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        };
        connected != 0 && available == 0
    }
}

fn require_transfer(count: Option<usize>) -> io::Result<usize> {
    count.ok_or_else(|| io::ErrorKind::Interrupted.into())
}

enum Completion {
    Input,
    OwnerExited,
    Timeout,
}

fn wait(
    owners: &[&ExitNotification],
    input: Option<HANDLE>,
    timeout: u32,
) -> io::Result<Completion> {
    if owners.len() > MAX_OWNERS {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if owners.is_empty() {
        let input = input.ok_or(io::ErrorKind::InvalidInput)?;
        return match unsafe { WaitForSingleObject(input, timeout) } {
            WAIT_OBJECT_0 => Ok(Completion::Input),
            WAIT_TIMEOUT => Ok(Completion::Timeout),
            _ => Err(io::Error::last_os_error()),
        };
    }
    let mut handles = [null_mut(); MAX_OWNERS + 1];
    for (slot, owner) in handles.iter_mut().zip(owners) {
        *slot = owner.0.as_raw_handle();
    }
    let mut count = owners.len();
    if let Some(input) = input {
        handles[count] = input;
        count += 1;
    }
    // Windows returns the lowest-index ready handle, so owners come first.
    let result = unsafe { WaitForMultipleObjects(count as u32, handles.as_ptr(), 0, timeout) };
    if result < WAIT_OBJECT_0 + owners.len() as u32 {
        Ok(Completion::OwnerExited)
    } else if input.is_some() && result == WAIT_OBJECT_0 + owners.len() as u32 {
        Ok(Completion::Input)
    } else if result == WAIT_TIMEOUT {
        Ok(Completion::Timeout)
    } else {
        Err(io::Error::last_os_error())
    }
}

fn timeout(deadline: Option<Instant>) -> u32 {
    deadline.map_or(INFINITE, |deadline| {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let milliseconds =
            remaining.as_millis() + u128::from(!remaining.subsec_nanos().is_multiple_of(1_000_000));
        milliseconds.min(u128::from(INFINITE - 1)) as u32
    })
}

fn check_deadline(deadline: Option<Instant>) -> io::Result<()> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_PIPE_DISCONNECTED_STATE, FILE_PIPE_MESSAGE_TYPE, FILE_PIPE_SERVER_END,
    };

    #[test]
    fn owner_exit_cancels_and_drains_a_pending_read_before_reuse() {
        use std::{io::Write, time::Duration};
        use windows_sys::Win32::Foundation::{GetLastError, SetLastError};

        let (reader, mut writer) = input_pipe().unwrap();
        let input = InheritedInput::new(reader).unwrap();
        let handle = input.handle.as_raw_handle();
        let (actor, actor_lifetime) = exit_notification().unwrap();
        let (network, network_lifetime) = exit_notification().unwrap();
        let mut bytes = [0; 8];
        let mut pending = false;
        let result = input.transfer(
            handle,
            &[&actor, &network],
            Some(Instant::now() + Duration::from_secs(2)),
            |count, operation| {
                let started = unsafe { ReadFile(handle, bytes.as_mut_ptr(), 8, count, operation) };
                let error = unsafe { GetLastError() };
                pending = started == 0 && error == ERROR_IO_PENDING;
                // Submit the real read before notifying the supervisor.
                drop(network_lifetime);
                unsafe { SetLastError(error) };
                started
            },
        );
        assert!(pending);
        assert_eq!(result.unwrap(), None);
        assert!(!InheritedInput::owner_exited(&[&actor]).unwrap());

        writer.write_all(b"metrics\n").unwrap();
        // A simultaneous owner exit takes precedence without consuming bytes.
        assert_eq!(
            input
                .read_until_owner_exit(&mut bytes, &[&network])
                .unwrap(),
            None
        );
        let count = input
            .read(
                &mut bytes,
                &[&actor],
                Some(Instant::now() + Duration::from_secs(2)),
            )
            .unwrap();
        assert_eq!(count, Some(bytes.len()));
        assert_eq!(&bytes, b"metrics\n");
        drop(writer);
        let count = input
            .read(
                &mut bytes,
                &[&actor],
                Some(Instant::now() + Duration::from_secs(2)),
            )
            .unwrap();
        assert_eq!(count, Some(0));
        drop(actor_lifetime);
    }

    #[test]
    fn remote_rejection_does_not_change_the_pipe_type() {
        let mut pipe = FILE_PIPE_LOCAL_INFORMATION {
            NamedPipeEnd: FILE_PIPE_CLIENT_END,
            NamedPipeState: FILE_PIPE_CONNECTED_STATE,
            NamedPipeType: FILE_PIPE_BYTE_STREAM_TYPE | FILE_PIPE_REJECT_REMOTE_CLIENTS,
            ..Default::default()
        };
        assert!(connected_byte_client(&pipe));
        pipe.NamedPipeType = FILE_PIPE_MESSAGE_TYPE | FILE_PIPE_REJECT_REMOTE_CLIENTS;
        assert!(!connected_byte_client(&pipe));
        pipe.NamedPipeType = FILE_PIPE_BYTE_STREAM_TYPE | FILE_PIPE_REJECT_REMOTE_CLIENTS;
        pipe.NamedPipeEnd = FILE_PIPE_SERVER_END;
        assert!(!connected_byte_client(&pipe));
        pipe.NamedPipeEnd = FILE_PIPE_CLIENT_END;
        pipe.NamedPipeState = FILE_PIPE_DISCONNECTED_STATE;
        assert!(!connected_byte_client(&pipe));
    }
}
