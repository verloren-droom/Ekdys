//! Explicit executable startup protection, never a library-loading side effect.

#[cfg(unix)]
use nix::sys::resource::{Resource, getrlimit, setrlimit};

/// Disable OS process dumps before an executable reads arguments, accepts
/// secrets or starts threads/VMs. Unix sets and verifies both core limits at
/// zero. Windows disables WER heap/crash/hang snapshots and verifies the flags.
/// Applications embedding the library must explicitly opt in.
pub fn disable_process_dumps() -> Result<(), &'static str> {
    #[cfg(unix)]
    return disable_unix_core_dumps();
    #[cfg(windows)]
    return disable_windows_error_snapshots();
}

#[cfg(unix)]
fn disable_unix_core_dumps() -> Result<(), &'static str> {
    setrlimit(Resource::RLIMIT_CORE, 0, 0).map_err(|_| "process_core_dump_unavailable")?;
    let limits = getrlimit(Resource::RLIMIT_CORE).map_err(|_| "process_core_dump_unavailable")?;
    if limits != (0, 0) {
        return Err("process_core_dump_unavailable");
    }
    Ok(())
}

#[cfg(windows)]
fn disable_windows_error_snapshots() -> Result<(), &'static str> {
    ekdys_windows_worker::disable_error_reporting()
        .map_err(|_| "process_dump_protection_unavailable")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use nix::errno::Errno;
    use std::{
        ffi::OsString,
        process::{Child, Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    const CHILD: &str = "process_dumps::tests::core_dump_child";
    const MODE: &str = "EKDYS_TEST_PROCESS_DUMP_MODE";

    struct OwnedChild(Child);

    impl Drop for OwnedChild {
        fn drop(&mut self) {
            // Only this directly owned child is signaled and reaped, including
            // an unwinding assertion. No PID discovery or global group signal.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn arguments() -> [OsString; 5] {
        [
            "--ignored",
            "--exact",
            CHILD,
            "--test-threads=1",
            "--nocapture",
        ]
        .map(OsString::from)
    }

    fn run_child(mode: &str) {
        let mut child = OwnedChild(
            Command::new(std::env::current_exe().unwrap())
                .args(arguments())
                .env(MODE, mode)
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .expect("start the isolated core-limit fixture"),
        );
        let seconds = if mode == "disable" { 10 } else { 3 };
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let result = loop {
            match child.0.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                _ => break None,
            }
        };
        // Cleanup precedes assertions even if the child failed or exceeded its
        // finite deadline. The parent's process-wide limits are never changed.
        drop(child);
        assert!(
            result.is_some_and(|status| status.success()),
            "core-limit child failed or exceeded its deadline"
        );
    }

    #[test]
    fn core_limits_are_explicit_inherited_and_leave_the_test_parent_unchanged() {
        let before = getrlimit(Resource::RLIMIT_CORE).unwrap();
        run_child("disable");
        assert_eq!(getrlimit(Resource::RLIMIT_CORE).unwrap(), before);
        run_child("disable");
        assert_eq!(getrlimit(Resource::RLIMIT_CORE).unwrap(), before);
    }

    #[test]
    #[ignore = "run only as the supervised exact child of the core-limit journey"]
    fn core_dump_child() {
        let actual: Vec<_> = std::env::args_os().skip(1).collect();
        assert_eq!(
            actual,
            arguments(),
            "core-limit fixture requires its exact isolated invocation"
        );
        match std::env::var(MODE).as_deref() {
            Ok("disable") => {
                disable_process_dumps().unwrap();
                assert_eq!(getrlimit(Resource::RLIMIT_CORE).unwrap(), (0, 0));
                disable_process_dumps().unwrap();
                run_child("inherited");
            }
            Ok("inherited") => {
                assert_eq!(getrlimit(Resource::RLIMIT_CORE).unwrap(), (0, 0));
                // An unprivileged child cannot undo the inherited hard limit.
                // Privileged execution is outside this fixture's qualification.
                assert_eq!(setrlimit(Resource::RLIMIT_CORE, 1, 1), Err(Errno::EPERM));
                assert_eq!(getrlimit(Resource::RLIMIT_CORE).unwrap(), (0, 0));
                disable_process_dumps().unwrap();
            }
            _ => panic!("core-limit fixture requires its parent-selected mode"),
        }
    }
}
