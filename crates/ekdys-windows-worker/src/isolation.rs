use super::LocalMemory;
use std::{
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    Security::{
        AccessCheck,
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorA, SDDL_REVISION_1},
        DuplicateTokenEx, EqualSid, FreeSid, GENERIC_MAPPING, GetTokenInformation,
        Isolation::DeriveAppContainerSidFromAppContainerName,
        PRIVILEGE_SET, PSID, SecurityIdentification, TOKEN_APPCONTAINER_INFORMATION,
        TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_GROUPS, TOKEN_INFORMATION_CLASS, TOKEN_QUERY,
        TokenAppContainerSid, TokenCapabilities, TokenElevation, TokenImpersonation,
        TokenIsAppContainer,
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
        SystemServices::{MAXIMUM_ALLOWED, PROCESS_MITIGATION_DYNAMIC_CODE_POLICY},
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

fn check_package_access(token: &Token) -> Result<(), &'static str> {
    // As in Chromium's CheckLpacToken, exercise both passes of the Windows
    // access check. Everyone receives both test bits in the user pass. The
    // package pass grants bit 1 to ordinary packages and bit 2 to restricted
    // packages. The check operates only on this in-memory security descriptor.
    const POLICY: &std::ffi::CStr =
        c"O:SYG:SYD:(A;;0x3;;;WD)(A;;0x1;;;S-1-15-2-1)(A;;0x2;;;S-1-15-2-2)";
    let mut descriptor = null_mut();
    // Conversion allocates a self-relative descriptor for LocalFree.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorA(
            POLICY.as_ptr().cast(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err("worker_package_access_descriptor");
    }
    let descriptor = LocalMemory(descriptor);
    let mut raw = null_mut();
    // AccessCheck accepts an identification token. The duplicate is query-only
    // and is never installed as the thread token.
    if unsafe {
        DuplicateTokenEx(
            token.0,
            TOKEN_QUERY,
            null(),
            SecurityIdentification,
            TokenImpersonation,
            &mut raw,
        )
    } == 0
    {
        return Err("worker_package_access_token");
    }
    let access_token = Token(raw);
    let mut privileges = PRIVILEGE_SET::default();
    let mut bytes = size_of::<PRIVILEGE_SET>() as u32;
    let mut granted = 0;
    let mut allowed = 0;
    // The policy uses explicit bits and requests no privileged rights.
    if unsafe {
        AccessCheck(
            descriptor.0,
            access_token.0,
            MAXIMUM_ALLOWED,
            &GENERIC_MAPPING::default(),
            &mut privileges,
            &mut bytes,
            &mut granted,
            &mut allowed,
        )
    } == 0
    {
        return Err("worker_package_access_query");
    }
    if allowed == 0 || granted != 0x2 {
        return Err("worker_low_privilege_container");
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
    // the handle owned below with only the rights used for admission.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut raw) }
        == 0
    {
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
    check_package_access(&token)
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
