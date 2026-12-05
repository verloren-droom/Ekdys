use super::*;
use crate::{bootstrap::provider::StartupKeyPurpose, encoding::encode_hex};
use nix::{errno::Errno, sys::signal::kill, unistd::Pid};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    thread,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-provider-child-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("provider child fixture creation failed: {error}"),
            }
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.0);
        if !thread::panicking() {
            result.expect("remove only this provider child fixture");
        }
    }
}

#[test]
fn deadline_and_inflight_cancellation_reap_the_owned_direct_child_before_returning() {
    let fixture = Fixture::new();
    let deployment = encode_hex(&[23; 16]);
    let snapshot = encode_hex(&[47; 32]);
    let request = crate::bootstrap::provider::StartupKeyRequest::from_hex(
        StartupKeyPurpose::Storage,
        &snapshot,
        &deployment,
        crate::bootstrap::provider::StartupProviderTrust::from_hex(&encode_hex(&[59; 32])).unwrap(),
    )
    .unwrap();
    let request = request.encode();
    let policy = ProviderCallPolicy::from_hex(
        &encode_hex(&[37; 32]),
        &deployment,
        &snapshot,
        "startup,storage",
    )
    .unwrap();

    for (name, inflight_cancel, expected) in [
        ("deadline.pid", false, "provider_process_timeout"),
        ("cancel.pid", true, "provider_process_cancelled"),
    ] {
        let marker = fixture.0.join(name);
        // Use the existing Unix interpreter directly; the test measures the
        // owned child's deadline/reaping, not admission of a generated script.
        // These builtins make no descendants and retain no protocol input.
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "printf '%s\\n' \"$$\" > \"$1\"\nwhile IFS= read -r line; do :; done\n",
                "ekdys-provider-child",
            ])
            .arg(&marker)
            .env_clear()
            .current_dir("/");
        let deadline = Instant::now() + Duration::from_millis(500);
        let cancelled = AtomicBool::new(false);
        let child = ProviderChild::spawn(command, deadline, &cancelled).unwrap();
        // The OS-returned PID is the lifetime owner's authority. A child may
        // time out before its first user-space instruction writes a marker.
        let pid = Pid::from_raw(i32::try_from(child.child.as_ref().unwrap().id()).unwrap());
        assert!(pid.as_raw() > 0);
        let result = thread::scope(|scope| {
            let watcher = inflight_cancel.then(|| {
                scope.spawn(|| {
                    let observation_deadline = Instant::now() + Duration::from_secs(1);
                    loop {
                        if let Ok(contents) = fs::read_to_string(&marker)
                            && contents.ends_with('\n')
                        {
                            assert_eq!(contents, format!("{}\n", pid.as_raw()));
                            assert_eq!(kill(pid, None), Ok(()));
                            cancelled.store(true, Ordering::Relaxed);
                            return;
                        }
                        assert!(
                            Instant::now() < observation_deadline,
                            "provider_fixture_pid_deadline"
                        );
                        thread::sleep(Duration::from_millis(1));
                    }
                })
            });
            let result = child.exchange(
                &request,
                &policy,
                Zeroizing::new([67; 32]),
                Zeroizing::new([79; 32]),
                deadline,
                &cancelled,
            );
            if let Some(watcher) = watcher {
                watcher.join().expect("provider fixture watcher failed");
            }
            result
        });
        assert_eq!(result.err(), Some(expected));
        assert_eq!(kill(pid, None), Err(Errno::ESRCH));
        if inflight_cancel {
            assert!(cancelled.load(Ordering::Relaxed));
        }
    }
}
