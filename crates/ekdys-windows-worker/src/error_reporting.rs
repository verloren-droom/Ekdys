use std::io;
use windows_sys::Win32::System::{
    ErrorReporting::{
        WER_FAULT_REPORTING_DISABLE_SNAPSHOT_CRASH, WER_FAULT_REPORTING_DISABLE_SNAPSHOT_HANG,
        WER_FAULT_REPORTING_FLAG_NO_HEAP_ON_QUEUE, WER_FAULT_REPORTING_FLAG_NOHEAP, WerGetFlags,
        WerSetFlags,
    },
    Threading::GetCurrentProcess,
};

const PRIVATE_REPORTING_FLAGS: u32 = WER_FAULT_REPORTING_FLAG_NOHEAP
    | WER_FAULT_REPORTING_FLAG_NO_HEAP_ON_QUEUE
    | WER_FAULT_REPORTING_DISABLE_SNAPSHOT_CRASH
    | WER_FAULT_REPORTING_DISABLE_SNAPSHOT_HANG;

/// Disable WER heap capture and crash/hang snapshots for a sensitive process.
/// Executable entry points call this before parsing arguments or reading input.
pub fn disable_error_reporting() -> io::Result<()> {
    let mut flags = 0;
    if unsafe { WerGetFlags(GetCurrentProcess(), &mut flags) } < 0
        || unsafe { WerSetFlags(flags | PRIVATE_REPORTING_FLAGS) } < 0
        || unsafe { WerGetFlags(GetCurrentProcess(), &mut flags) } < 0
        || flags & PRIVATE_REPORTING_FLAGS != PRIVATE_REPORTING_FLAGS
    {
        return Err(io::Error::other("process_dump_protection_unavailable"));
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
    }
}
