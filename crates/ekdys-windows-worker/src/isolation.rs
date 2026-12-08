use std::{mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    Security::{
        AllocateAndInitializeSid, CheckTokenMembershipEx, EqualSid, FreeSid, GetTokenInformation,
        Isolation::DeriveAppContainerSidFromAppContainerName, PSID, SID_IDENTIFIER_AUTHORITY,
        TOKEN_APPCONTAINER_INFORMATION, TOKEN_ELEVATION, TOKEN_GROUPS, TOKEN_INFORMATION_CLASS,
        TOKEN_QUERY, TokenAppContainerSid, TokenCapabilities, TokenElevation, TokenIsAppContainer,
    },
    Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
    System::{
        Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        Diagnostics::Debug::IsDebuggerPresent,
        JobObjects::{
            JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
            JOB_OBJECT_LIMIT_PROCESS_TIME, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            QueryInformationJobObject,
        },
        SystemServices::PROCESS_MITIGATION_DYNAMIC_CODE_POLICY,
        Threading::{
            GetCurrentProcess, GetProcessMitigationPolicy, OpenProcessToken,
            ProcessDynamicCodePolicy,
        },
    },
};

pub(super) const WORKER_PROFILE: &str = "app.ekdys.worker";
pub(super) const WORKER_PROCESS_MEMORY: usize = 64 * 1024 * 1024;
pub(super) const WORKER_CPU_TIME: i64 = 2 * 10_000_000;
pub(super) const REQUIRED_JOB_LIMITS: u32 = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
    | JOB_OBJECT_LIMIT_PROCESS_MEMORY
    | JOB_OBJECT_LIMIT_PROCESS_TIME;

struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        // The successful OpenProcessToken call transfers this single handle.
        unsafe { CloseHandle(self.0) };
    }
}

pub(super) struct ContainerSid(pub(super) PSID);

impl ContainerSid {
    pub(super) fn worker() -> Option<Self> {
        let name: Vec<_> = WORKER_PROFILE.encode_utf16().chain([0]).collect();
        let mut sid = null_mut();
        // Win32 reads the terminated name and returns an owned SID on success.
        let status = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
        (status >= 0 && !sid.is_null()).then(|| Self(sid))
    }
}

impl Drop for ContainerSid {
    fn drop(&mut self) {
        // The SID was allocated by DeriveAppContainerSidFromAppContainerName.
        unsafe { FreeSid(self.0) };
    }
}

fn check_package_groups() -> Result<(), &'static str> {
    // See WinNT.h's SECURITY_APP_PACKAGE_AUTHORITY and SECURITY_BUILTIN_PACKAGE_*.
    // An LPAC token is excluded from ALL APPLICATION PACKAGES (S-1-15-2-1)
    // and is a member of ALL RESTRICTED APPLICATION PACKAGES (S-1-15-2-2).
    const INCLUDE_APP_CONTAINER: u32 = 1;
    let authority = SID_IDENTIFIER_AUTHORITY {
        Value: [0, 0, 0, 0, 0, 15],
    };
    for (rid, expected) in [(1, 0), (2, 1)] {
        let mut raw = null_mut();
        // The API copies the authority and two RIDs and returns a FreeSid-owned SID.
        if unsafe { AllocateAndInitializeSid(&authority, 2, 2, rid, 0, 0, 0, 0, 0, 0, &mut raw) }
            == 0
        {
            return Err("worker_package_group_identity");
        }
        let sid = ContainerSid(raw);
        let mut member = 0;
        // A null handle checks this thread's effective token. Include the
        // AppContainer groups when asking the OS for effective membership.
        if unsafe { CheckTokenMembershipEx(null_mut(), sid.0, INCLUDE_APP_CONTAINER, &mut member) }
            == 0
        {
            return Err("worker_package_group_query");
        }
        if member != expected {
            return Err("worker_low_privilege_container");
        }
    }
    Ok(())
}

fn query_token<T>(token: &Token, class: TOKEN_INFORMATION_CLASS, value: &mut T) -> bool {
    let mut bytes = 0;
    // Each call pairs its information class with the matching Win32 type.
    // The destination and returned byte count are valid for the whole call.
    unsafe {
        GetTokenInformation(
            token.0,
            class,
            std::ptr::from_mut(value).cast(),
            size_of::<T>() as u32,
            &mut bytes,
        ) != 0
    }
}

fn check_worker_token(expected: &ContainerSid) -> Result<(), &'static str> {
    let mut raw = null_mut();
    // GetCurrentProcess returns a pseudo handle. OpenProcessToken creates
    // the query-only token handle owned below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return Err("worker_open_token");
    }
    let token = Token(raw);
    let mut container = 0u32;
    let mut elevated = TOKEN_ELEVATION::default();
    let mut capabilities = TOKEN_GROUPS::default();
    // TokenAppContainerSid packs the structure and SID into the caller's
    // buffer. A SID contains a header and at most 15 32-bit subauthorities.
    #[repr(C)]
    struct Identity {
        info: TOKEN_APPCONTAINER_INFORMATION,
        sid: [u32; 17],
    }
    let mut identity = Identity {
        info: TOKEN_APPCONTAINER_INFORMATION::default(),
        sid: [0; 17],
    };
    if !query_token(&token, TokenIsAppContainer, &mut container) || container != 1 {
        return Err("worker_app_container");
    }
    check_package_groups()?;
    if !query_token(&token, TokenElevation, &mut elevated) || elevated.TokenIsElevated != 0 {
        return Err("worker_elevated_token");
    }
    if !query_token(&token, TokenCapabilities, &mut capabilities) || capabilities.GroupCount != 0 {
        return Err("worker_token_capabilities");
    }
    if !query_token(&token, TokenAppContainerSid, &mut identity)
        || identity.info.TokenAppContainer.is_null()
        // Both SIDs come from the OS. The token SID is owned by identity.
        || unsafe { EqualSid(identity.info.TokenAppContainer, expected.0) } == 0
    {
        return Err("worker_token_identity");
    }
    Ok(())
}

fn has_worker_limits() -> bool {
    let mut job = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // NULL selects the calling process's own job. The buffer has the exact
    // structure for JobObjectExtendedLimitInformation.
    if unsafe {
        QueryInformationJobObject(
            null_mut(),
            JobObjectExtendedLimitInformation,
            std::ptr::from_mut(&mut job).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            null_mut(),
        )
    } == 0
    {
        return false;
    }
    let basic = job.BasicLimitInformation;
    basic.LimitFlags & REQUIRED_JOB_LIMITS == REQUIRED_JOB_LIMITS
        && basic.LimitFlags & (JOB_OBJECT_LIMIT_BREAKAWAY_OK | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)
            == 0
        && basic.ActiveProcessLimit == 1
        && (1..=WORKER_CPU_TIME).contains(&basic.PerProcessUserTimeLimit)
        && (1..=WORKER_PROCESS_MEMORY).contains(&job.ProcessMemoryLimit)
}

fn blocks_dynamic_code() -> bool {
    let mut policy = PROCESS_MITIGATION_DYNAMIC_CODE_POLICY::default();
    // The output type matches ProcessDynamicCodePolicy. Only the ProhibitDynamicCode
    // bit may be set. The documented opt-out and downgrade bits must be clear.
    unsafe {
        GetProcessMitigationPolicy(
            GetCurrentProcess(),
            ProcessDynamicCodePolicy,
            std::ptr::from_mut(&mut policy).cast(),
            size_of::<PROCESS_MITIGATION_DYNAMIC_CODE_POLICY>(),
        ) != 0
            && policy.Anonymous.Flags == 1
    }
}

/// Validate the actual inherited execution boundary before reading a request.
/// A command-line switch or an unconfined worker process cannot satisfy it.
pub fn admit_current_worker() -> Result<(), &'static str> {
    let expected = ContainerSid::worker().ok_or("worker_container_identity")?;
    check_worker_token(&expected)?;
    if !has_worker_limits() {
        return Err("worker_job_limits");
    }
    if !blocks_dynamic_code() {
        return Err("worker_dynamic_code_policy");
    }
    // The native supervisor owns crash events. The process must not run
    // with an unobserved second-chance exception path into error reporting.
    if unsafe { IsDebuggerPresent() } == 0 {
        return Err("worker_crash_supervisor");
    }
    // The process owns these inherited standard handles and does not close
    // them through the inspection call.
    if ![STD_INPUT_HANDLE, STD_OUTPUT_HANDLE]
        .into_iter()
        .all(|slot| unsafe {
            let handle = GetStdHandle(slot);
            !handle.is_null()
                && handle != INVALID_HANDLE_VALUE
                && GetFileType(handle) == FILE_TYPE_PIPE
        })
    {
        return Err("worker_standard_pipes");
    }
    Ok(())
}
