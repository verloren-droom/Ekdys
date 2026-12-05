use super::*;
use crate::Cancellation;
use nix::{
    fcntl::{FcntlArg, FdFlag, fcntl},
    unistd::{Pid, getpgid, getpgrp},
};
use std::{
    io::{Read, Write},
    os::fd::AsRawFd,
    process::Command,
    sync::mpsc,
    thread,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(5);
const CHILD: &str = "EKDYS_EXECUTOR_POSIX_TEST_CHILD";
const MARKER: &str = "EKDYS_EXECUTOR_TEST_MARKER";

fn isolated(name: &str, run: impl FnOnce()) {
    if std::env::var_os(CHILD).as_deref() == Some(std::ffi::OsStr::new(name)) {
        run();
        return;
    }
    // Model a non-CLOEXEC setup window away from unrelated test spawns.
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, name)
        .env(MARKER, "synthetic-test-value")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "isolated POSIX launch failed:\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

fn launch(
    command: WorkerCommand,
    channel: impl FnOnce() -> io::Result<(UnixStream, UnixStream)>,
) -> (Result<WorkerProcess, ExecutorError>, ExecutionReport) {
    let started = Instant::now();
    let mut report = DeadlineReport {
        stage: crate::DeadlineStage::BeforeSpawn,
        elapsed_ms: 0,
        spawn_started_ms: None,
        spawn_finished_ms: None,
        request_frame_bytes: 0,
        request_written: 0,
        response_received: 0,
        response_frame_bytes: None,
        response_eof: false,
        worker_exited: false,
    };
    let mut execution = ExecutionReport::default();
    let result = start(
        command,
        started,
        started + WAIT,
        &Cancellation::default(),
        &mut report,
        &mut execution,
        channel,
    );
    (result, execution)
}

fn shell(script: &str) -> WorkerCommand {
    let mut command = WorkerCommand::new("/bin/sh");
    command.arg("-c").arg(script);
    command
}

fn response(mut worker: WorkerProcess) -> String {
    let socket = worker.socket.as_mut().unwrap();
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(WAIT)).unwrap();
    let mut output = String::new();
    socket.read_to_string(&mut output).unwrap();
    assert!(worker.child.as_mut().unwrap().wait().unwrap().success());
    worker.cleanup().unwrap();
    output
}

#[test]
fn channel_preparation_overlaps_setup_but_spawn_waits_for_safe_inheritance() {
    isolated(
        "unix::launch::posix_tests::channel_preparation_overlaps_setup_but_spawn_waits_for_safe_inheritance",
        || {
            let (entered, ready) = mpsc::sync_channel(1);
            let (release, released) = mpsc::sync_channel(1);
            let descriptor_owner = thread::spawn(move || {
                crate::with_descriptor_setup(
                    Some(Instant::now() + WAIT),
                    || Ok(()),
                    (),
                    || {
                        let (descriptor, _peer) = UnixStream::pair().unwrap();
                        let original = FdFlag::from_bits_truncate(
                            fcntl(&descriptor, FcntlArg::F_GETFD).unwrap(),
                        );
                        fcntl(&descriptor, FcntlArg::F_SETFD(FdFlag::empty())).unwrap();
                        entered.send(descriptor.as_raw_fd()).unwrap();
                        let result = released.recv_timeout(WAIT);
                        // Restore before releasing preparation to any inheriting spawn.
                        fcntl(&descriptor, FcntlArg::F_SETFD(original)).unwrap();
                        result.map_err(|_| ())
                    },
                )
            });
            let descriptor = ready.recv_timeout(WAIT).unwrap();
            let (prepared, preparation) = mpsc::sync_channel(1);
            let (finished, completion) = mpsc::sync_channel(1);
            let owner = thread::spawn(move || {
                let result = launch(
                    shell(&format!(
                        "test ! -e {}/{descriptor} && printf safe",
                        if cfg!(target_os = "linux") {
                            "/proc/self/fd"
                        } else {
                            "/dev/fd"
                        }
                    )),
                    || {
                        let channel = UnixStream::pair()?;
                        prepared.send(()).unwrap();
                        Ok(channel)
                    },
                );
                finished.send(result).unwrap();
            });
            // A functional observation much wider than the product latency gate.
            let observed = preparation.recv_timeout(Duration::from_millis(500));
            let prematurely_spawned = completion.recv_timeout(Duration::from_millis(50));
            release.send(()).unwrap();
            descriptor_owner.join().unwrap().unwrap();
            let completed = prematurely_spawned.or_else(|_| completion.recv_timeout(WAIT));
            owner.join().unwrap();
            let (worker, _) = completed.unwrap();
            let output = response(worker.unwrap());
            assert_eq!(observed, Ok(()), "setup must not require exclusive launch");
            assert_eq!(output, "safe", "temporary non-CLOEXEC descriptor leaked");
        },
    );
}

#[test]
fn posix_worker_has_fixed_directory_empty_environment_and_own_group_then_recovers() {
    isolated(
        "unix::launch::posix_tests::posix_worker_has_fixed_directory_empty_environment_and_own_group_then_recovers",
        || {
            assert!(std::env::var_os(MARKER).is_some());
            let directory = std::env::current_dir().unwrap();
            let group = getpgrp();
            let (worker, report) = launch(
                shell(
                    "test \"$(pwd)\" = / && test -z \"${EKDYS_EXECUTOR_TEST_MARKER+x}\" && printf ready && read -r line && test \"$line\" = go",
                ),
                UnixStream::pair,
            );
            let mut worker = worker.unwrap();
            let pid = Pid::from_raw(worker.child.as_ref().unwrap().id() as i32);
            assert_eq!(getpgid(Some(pid)).unwrap(), pid);
            assert_eq!(getpgrp(), group);
            let socket = worker.socket.as_mut().unwrap();
            socket.set_nonblocking(false).unwrap();
            socket.set_read_timeout(Some(WAIT)).unwrap();
            let mut ready = [0; 5];
            socket.read_exact(&mut ready).unwrap();
            assert_eq!(&ready, b"ready");
            socket.write_all(b"go\n").unwrap();
            assert_eq!(response(worker), "");
            assert!(report.spawn_started_us.is_some() && report.spawn_finished_us.is_some());
            #[cfg(target_os = "linux")]
            {
                assert!(
                    report.launch_wait_started_us.unwrap() <= report.launch_admitted_us.unwrap()
                );
                assert!(report.launch_admitted_us.unwrap() <= report.spawn_started_us.unwrap());
            }
            #[cfg(target_os = "macos")]
            {
                assert_eq!(report.launch_wait_started_us, None);
                assert_eq!(report.launch_admitted_us, None);
            }
            let (failed, report) = launch(
                WorkerCommand::new("/nonexistent-ekdys-posix-worker"),
                UnixStream::pair,
            );
            assert!(matches!(failed, Err(ExecutorError::Spawn)));
            assert!(report.spawn_started_us.is_some() && report.spawn_finished_us.is_some());
            assert_eq!(std::env::current_dir().unwrap(), directory);
            assert_eq!(getpgrp(), group);
            let (fresh, _) = launch(shell("printf recovered"), UnixStream::pair);
            assert_eq!(response(fresh.unwrap()), "recovered");
        },
    );
}
