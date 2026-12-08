use super::isolation::{ContainerSid, REQUIRED_JOB_LIMITS, WORKER_CPU_TIME, WORKER_PROCESS_MEMORY};
use std::{
    ffi::OsStr,
    fs::OpenOptions,
    io::{self, PipeReader, PipeWriter, Read, pipe},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
    rc::Rc,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, DBG_CONTINUE, DBG_EXCEPTION_NOT_HANDLED, DUPLICATE_SAME_ACCESS,
        DuplicateHandle, ERROR_BROKEN_PIPE, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_DATA,
        ERROR_SEM_TIMEOUT, ERROR_TIMEOUT, EXCEPTION_BREAKPOINT, HANDLE, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::SECURITY_CAPABILITIES,
    System::{
        Diagnostics::Debug::{
            CREATE_PROCESS_DEBUG_EVENT, ContinueDebugEvent, DEBUG_EVENT, EXCEPTION_DEBUG_EVENT,
            EXIT_PROCESS_DEBUG_EVENT, LOAD_DLL_DEBUG_EVENT, WaitForDebugEventEx,
        },
        JobObjects::{
            CreateJobObjectW, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
        },
        Pipes::PeekNamedPipe,
        SystemInformation::GetSystemDirectoryW,
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DEBUG_ONLY_THIS_PROCESS, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
            GetCurrentProcess, GetExitCodeProcess, InitializeProcThreadAttributeList,
            LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
            PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
            UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

const MITIGATIONS: u64 = (1 << 28) | (1 << 32) | (1 << 36) | (1 << 52) | (1 << 60);
const ALL_APPLICATION_PACKAGES_OPT_OUT: u32 = 1;

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut result: Vec<_> = value.encode_wide().collect();
    if result.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    result.push(0);
    Ok(result)
}

fn set_job_limits(job: &OwnedHandle) -> io::Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = REQUIRED_JOB_LIMITS;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    limits.BasicLimitInformation.PerProcessUserTimeLimit = WORKER_CPU_TIME;
    limits.ProcessMemoryLimit = WORKER_PROCESS_MEMORY;
    // The live job and the limits structure belong to this call.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn inherited(source: &impl AsRawHandle) -> io::Result<OwnedHandle> {
    let mut result = null_mut();
    // Duplicate from this process into itself. Only the duplicate is inheritable.
    if unsafe {
        let current = GetCurrentProcess();
        DuplicateHandle(
            current,
            source.as_raw_handle(),
            current,
            &mut result,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // A successful DuplicateHandle returned an owned Win32 handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(result) })
}

struct Attributes<'a> {
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    _storage: Vec<usize>,
    _borrowed: std::marker::PhantomData<&'a ()>,
}

impl<'a> Attributes<'a> {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // Win32 reports the required allocation for a null list.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        if io::Error::last_os_error().raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32)
            || size == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = storage.as_mut_ptr().cast();
        // This aligned allocation remains live through DeleteProcThreadAttributeList.
        if unsafe { InitializeProcThreadAttributeList(list, count, 0, &mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            list,
            _storage: storage,
            _borrowed: std::marker::PhantomData,
        })
    }

    fn set<T>(&mut self, attribute: u32, value: &'a T) -> io::Result<()> {
        // CreateProcessW reads the attributes by reference. The typed values
        // remain alive while the list is owned.
        if unsafe {
            UpdateProcThreadAttribute(
                self.list,
                0,
                attribute as usize,
                std::ptr::from_ref(value).cast(),
                size_of::<T>(),
                null_mut(),
                null(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Attributes<'_> {
    fn drop(&mut self) {
        // Delete only the list initialized in owned storage.
        unsafe { DeleteProcThreadAttributeList(self.list) };
    }
}

pub struct WorkerProcess {
    job: OwnedHandle,
    process: OwnedHandle,
    process_id: u32,
    exit_event: bool,
    initial_breakpoint: bool,
    // Win32 dispatches debug events only on the process-creation thread.
    _creation_thread: std::marker::PhantomData<Rc<()>>,
}

impl WorkerProcess {
    /// Start the absolute, trusted worker with only this call's three standard
    /// handles, a system-only environment and an unnamed one-process job.
    pub fn spawn(path: &Path) -> io::Result<(Self, PipeWriter, ResponsePipe)> {
        if !path.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let image = wide(path.as_os_str())?;
        let environment = super::environment::worker_environment()?;
        let mut directory = [0u16; 260];
        // The operating system fills this fixed buffer with the system directory.
        let size = unsafe { GetSystemDirectoryW(directory.as_mut_ptr(), directory.len() as u32) };
        if size == 0 || size as usize >= directory.len() {
            return Err(io::Error::last_os_error());
        }
        let sid = ContainerSid::worker().ok_or(io::ErrorKind::PermissionDenied)?;
        let capabilities = SECURITY_CAPABILITIES {
            AppContainerSid: sid.0,
            ..Default::default()
        };
        let (request, input) = pipe()?;
        let (output, response) = pipe()?;
        let null_output = OpenOptions::new().write(true).open("NUL")?;
        let child_input = inherited(&request)?;
        let child_output = inherited(&response)?;
        let child_stderr = inherited(&null_output)?;
        drop((request, response, null_output));
        let child_handles = [
            child_input.as_raw_handle(),
            child_output.as_raw_handle(),
            child_stderr.as_raw_handle(),
        ];
        // An unnamed job with default security attributes is not inherited.
        let raw_job = unsafe { CreateJobObjectW(null(), null()) };
        if raw_job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = unsafe { OwnedHandle::from_raw_handle(raw_job) };
        set_job_limits(&job)?;
        let jobs = [job.as_raw_handle()];
        let mut info = PROCESS_INFORMATION::default();
        let mut attributes = Attributes::new(5)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &child_handles)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &capabilities)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, &MITIGATIONS)?;
        attributes.set(
            PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
            &ALL_APPLICATION_PACKAGES_OPT_OUT,
        )?;
        let mut startup = STARTUPINFOEXW {
            lpAttributeList: attributes.list,
            ..Default::default()
        };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        [
            startup.StartupInfo.hStdInput,
            startup.StartupInfo.hStdOutput,
            startup.StartupInfo.hStdError,
        ] = child_handles;
        let mut command = Vec::with_capacity(image.len() + 2);
        command.push(u16::from(b'"'));
        command.extend_from_slice(&image[..image.len() - 1]);
        command.extend([u16::from(b'"'), 0]);
        // CreateProcessW borrows every buffer until it returns. The handle
        // list prevents the new process from receiving any other handle.
        let created = unsafe {
            CreateProcessW(
                image.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_SUSPENDED
                    | EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_UNICODE_ENVIRONMENT
                    | DEBUG_ONLY_THIS_PROCESS
                    | CREATE_NO_WINDOW,
                environment.as_ptr().cast(),
                directory.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        };
        if created == 0 {
            return Err(io::Error::last_os_error());
        }
        drop(attributes);
        let process = Self {
            job,
            // Successful creation transfers distinct caller-owned process/thread handles.
            process: unsafe { OwnedHandle::from_raw_handle(info.hProcess) },
            process_id: info.dwProcessId,
            exit_event: false,
            initial_breakpoint: true,
            _creation_thread: std::marker::PhantomData,
        };
        let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
        drop((child_input, child_output, child_stderr));
        // The job was attached atomically before any child instruction ran.
        if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
            let error = io::Error::last_os_error();
            process.finish()?;
            return Err(error);
        }
        Ok((process, input, ResponsePipe(output)))
    }

    /// Handle one native event on the launch thread. Unhandled exceptions end
    /// the job while the debuggee is stopped, before Windows can collect a dump.
    pub fn service(&mut self, wait_ms: u32) -> io::Result<Option<u32>> {
        if !self.exit_event {
            let mut event = DEBUG_EVENT::default();
            // The output buffer is the documented DEBUG_EVENT object.
            if unsafe { WaitForDebugEventEx(&mut event, wait_ms) } == 0 {
                let error = io::Error::last_os_error();
                return if matches!(
                    error.raw_os_error().map(|code| code as u32),
                    Some(ERROR_SEM_TIMEOUT | ERROR_TIMEOUT)
                ) {
                    Ok(None)
                } else {
                    Err(error)
                };
            }
            if event.dwProcessId != self.process_id {
                return Err(io::Error::other("worker_debug_owner_changed"));
            }
            let mut disposition = DBG_CONTINUE;
            let mut crash_cleanup = Ok(());
            match event.dwDebugEventCode {
                // Win32 transfers these file handles to the debugger. The
                // debugger event's process/thread handles are OS-managed.
                CREATE_PROCESS_DEBUG_EVENT => {
                    close_debug_file(unsafe { event.u.CreateProcessInfo.hFile })
                }
                LOAD_DLL_DEBUG_EVENT => close_debug_file(unsafe { event.u.LoadDll.hFile }),
                EXIT_PROCESS_DEBUG_EVENT => self.exit_event = true,
                EXCEPTION_DEBUG_EVENT => {
                    // The debug event tag identifies the initialized union field.
                    let exception = unsafe { event.u.Exception };
                    if self.initial_breakpoint
                        && exception.ExceptionRecord.ExceptionCode == EXCEPTION_BREAKPOINT
                        && exception.dwFirstChance != 0
                    {
                        self.initial_breakpoint = false;
                    } else if exception.dwFirstChance != 0 {
                        disposition = DBG_EXCEPTION_NOT_HANDLED;
                    } else {
                        crash_cleanup = self.terminate();
                    }
                }
                _ => (),
            }
            // Continue the same event while its process/thread IDs are still held.
            if unsafe { ContinueDebugEvent(event.dwProcessId, event.dwThreadId, disposition) } == 0
            {
                return Err(io::Error::last_os_error());
            }
            crash_cleanup?;
        }
        // The process handle becomes signalled after the exit event is acknowledged.
        if self.exit_event {
            match unsafe { WaitForSingleObject(self.process.as_raw_handle(), wait_ms) } {
                WAIT_TIMEOUT => return Ok(None),
                WAIT_OBJECT_0 => (),
                _ => return Err(io::Error::last_os_error()),
            }
            let mut code = 0;
            if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(Some(code));
        }
        Ok(None)
    }

    fn terminate(&self) -> io::Result<()> {
        // The job handle belongs exclusively to this invocation.
        if unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<()> {
        if self.service(0)?.is_some() {
            return Ok(());
        }
        self.terminate()?;
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if self.service(1)?.is_some() {
                return Ok(());
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}

fn close_debug_file(file: HANDLE) {
    if !file.is_null() && file != INVALID_HANDLE_VALUE {
        // This optional debug event handle is transferred to the debugger.
        unsafe { CloseHandle(file) };
    }
}

pub struct ResponsePipe(PipeReader);

impl Read for ResponsePipe {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let mut available = 0;
        // Peek does not consume data. This wrapper is the pipe's only reader.
        if unsafe {
            PeekNamedPipe(
                self.0.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            return match error.raw_os_error().map(|code| code as u32) {
                Some(ERROR_BROKEN_PIPE) => Ok(0),
                Some(ERROR_NO_DATA) => Err(io::ErrorKind::WouldBlock.into()),
                _ => Err(error),
            };
        }
        if available == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let amount = bytes.len().min(available as usize);
        self.0.read(&mut bytes[..amount])
    }
}
