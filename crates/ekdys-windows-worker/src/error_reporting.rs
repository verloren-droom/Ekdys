use std::io;
use windows_sys::Win32::{
    Foundation::ERROR_NOT_FOUND,
    System::{
        Diagnostics::Debug::FACILITY_WIN32,
        ErrorReporting::{
            WER_FAULT_REPORTING_DISABLE_SNAPSHOT_CRASH, WER_FAULT_REPORTING_DISABLE_SNAPSHOT_HANG,
            WER_FAULT_REPORTING_FLAG_NO_HEAP_ON_QUEUE, WER_FAULT_REPORTING_FLAG_NOHEAP,
            WerGetFlags, WerSetFlags,
        },
        Threading::GetCurrentProcess,
    },
};

// HRESULT_FROM_WIN32(ERROR_NOT_FOUND)
const NO_REPORTING_SETTINGS: i32 = (0x8000_0000 | (FACILITY_WIN32 << 16) | ERROR_NOT_FOUND) as i32;

const PRIVATE_REPORTING_FLAGS: u32 = WER_FAULT_REPORTING_FLAG_NOHEAP
    | WER_FAULT_REPORTING_FLAG_NO_HEAP_ON_QUEUE
    | WER_FAULT_REPORTING_DISABLE_SNAPSHOT_CRASH
    | WER_FAULT_REPORTING_DISABLE_SNAPSHOT_HANG;

/// Disable WER heap capture and crash/hang snapshots for a sensitive process.
/// Executable entry points call this before parsing arguments or reading input.
pub fn disable_error_reporting() -> io::Result<()> {
    let mut flags = 0;
    let process = unsafe { GetCurrentProcess() };
    let read = unsafe { WerGetFlags(process, &mut flags) };
    // A fresh process has no explicit WER settings. Preserve any flags WER
    // returned for a configured process, and fail for other query errors.
    if read == NO_REPORTING_SETTINGS {
        flags = 0;
    } else if read < 0 {
        return Err(io::Error::other(format!(
            "WerGetFlags before setup: {read:#010x}"
        )));
    }
    let write = unsafe { WerSetFlags(flags | PRIVATE_REPORTING_FLAGS) };
    if write < 0 {
        return Err(io::Error::other(format!("WerSetFlags: {write:#010x}")));
    }
    let verified = unsafe { WerGetFlags(process, &mut flags) };
    if verified < 0 {
        return Err(io::Error::other(format!(
            "WerGetFlags after setup: {verified:#010x}"
        )));
    }
    if flags & PRIVATE_REPORTING_FLAGS != PRIVATE_REPORTING_FLAGS {
        return Err(io::Error::other(format!(
            "WER returned incomplete flags: {flags:#010x}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_error_reporting_flags_are_disabled_and_verified() {
        disable_error_reporting().unwrap();
        let mut flags = 0;
        assert!(unsafe { WerGetFlags(GetCurrentProcess(), &mut flags) } >= 0);
        assert_eq!(flags & PRIVATE_REPORTING_FLAGS, PRIVATE_REPORTING_FLAGS);
        disable_error_reporting().unwrap();
    }
}
