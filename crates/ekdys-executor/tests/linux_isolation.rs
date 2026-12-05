#![cfg(target_os = "linux")]

use ekdys_executor::{Cancellation, ExecutionReport, ExecutorError, WorkerCommand, execute};
use std::{
    io::{BufRead, BufReader, Write},
    os::{
        fd::OwnedFd,
        unix::{net::UnixStream, process::ExitStatusExt},
    },
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn refuse_before_input(
    worker: &std::path::Path,
    configure: impl FnOnce(&mut Command),
    close_parent: impl FnOnce(),
) {
    let (channel, peer) = UnixStream::pair().unwrap();
    let mut command = Command::new(worker);
    command
        .stdin(Stdio::from(OwnedFd::from(peer.try_clone().unwrap())))
        .stdout(Stdio::from(OwnedFd::from(peer)))
        .stderr(Stdio::null());
    configure(&mut command);
    let mut child = command.spawn().unwrap();
    drop(command);
    close_parent();
    // Keep the request channel open without supplying even a frame header.
    // The admission failure must precede blocking input or VM execution.
    let deadline = Instant::now() + Duration::from_secs(1);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("worker reached input wait before refusing its launch resources");
        }
        thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(
        status.code(),
        Some(i32::from(ekdys_executor::WORKER_LIMITS_EXIT_CODE)),
        "{status}"
    );
    drop(channel);
}

#[test]
#[ignore = "requires a disposable Linux VM with procfs absent or substituted"]
fn unavailable_procfs_is_refused_before_input() {
    let worker = PathBuf::from(std::env::var_os("EKDYS_TEST_LINUX_WORKER").unwrap());
    refuse_before_input(&worker, |_| {}, || {});
}

#[test]
#[ignore = "requires the same-source worker in a disposable Linux VM"]
fn inherited_descriptors_are_refused_before_input_then_fresh_worker_recovers() {
    use nix::{
        fcntl::{FcntlArg, OFlag, fcntl},
        unistd::{close, pipe2},
    };
    use std::os::fd::{AsFd, BorrowedFd};

    // F_DUPFD deliberately removes CLOEXEC. Keep the sole raw owner explicit;
    // ordinary std/nix-owned descriptors retain their usual CLOEXEC setting.
    struct Inherited(i32);
    impl Drop for Inherited {
        fn drop(&mut self) {
            close(self.0).unwrap();
        }
    }
    let worker = PathBuf::from(std::env::var_os("EKDYS_TEST_LINUX_WORKER").unwrap());
    let refused = |descriptor: BorrowedFd<'_>, minimum| {
        let inherited = Inherited(fcntl(descriptor, FcntlArg::F_DUPFD(minimum)).unwrap());
        refuse_before_input(&worker, |_| {}, || drop(inherited));
    };
    let file = std::fs::File::open("/tmp/marker").unwrap();
    let (socket, _peer) = UnixStream::pair().unwrap();
    let (read, write) = pipe2(OFlag::O_CLOEXEC).unwrap();
    for minimum in [3, 128] {
        refused(file.as_fd(), minimum);
        refused(socket.as_fd(), minimum);
        refused(write.as_fd(), minimum);
    }
    // The worker no longer retains the pipe's inherited write end. Its parent
    // releases the original owner; EOF proves the final endpoint was closed.
    drop(write);
    let mut eof = [0];
    assert_eq!(nix::unistd::read(&read, &mut eof).unwrap(), 0);
    let mut report = ExecutionReport::default();
    assert_eq!(
        execute(
            WorkerCommand::new(&worker),
            "globalThis.handle = x => x;",
            "{\"fresh\":true}",
            Duration::from_secs(1),
            &Cancellation::default(),
            &mut report,
        )
        .unwrap(),
        "{\"fresh\":true}",
    );
    assert!(report.cleanup_finished_us.is_some());
}

#[test]
#[ignore = "requires the same-source worker in a disposable Linux VM"]
fn redirected_standard_descriptors_are_refused_before_input_then_fresh_worker_recovers() {
    use nix::{fcntl::OFlag, unistd::pipe2};
    use std::fs::{File, OpenOptions};

    let worker = PathBuf::from(std::env::var_os("EKDYS_TEST_LINUX_WORKER").unwrap());
    let path = std::env::temp_dir().join(format!("ekdys-stdio-{}", std::process::id()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    for diagnostic in [false, true] {
        let (socket, _peer) = UnixStream::pair().unwrap();
        let (read, write) = pipe2(OFlag::O_CLOEXEC).unwrap();
        for target in [
            Stdio::from(file.try_clone().unwrap()),
            Stdio::from(OwnedFd::from(socket)),
            Stdio::from(write),
            // stdout must be the protocol endpoint; stderr must be /dev/null.
            Stdio::from(File::open("/dev/zero").unwrap()),
        ] {
            refuse_before_input(
                &worker,
                |command| {
                    if diagnostic {
                        command.stderr(target);
                    } else {
                        command.stdout(target);
                    }
                },
                || {},
            );
        }
        let mut byte = [0];
        assert_eq!(nix::unistd::read(&read, &mut byte).unwrap(), 0);
    }
    refuse_before_input(
        &worker,
        |command| {
            command.stdout(Stdio::null());
        },
        || {},
    );
    assert_eq!(file.metadata().unwrap().len(), 0);
    drop(file);
    std::fs::remove_file(path).unwrap();
    let mut report = ExecutionReport::default();
    assert_eq!(
        execute(
            WorkerCommand::new(&worker),
            "globalThis.handle = x => x;",
            "null",
            Duration::from_secs(1),
            &Cancellation::default(),
            &mut report
        )
        .unwrap(),
        "null"
    );
    assert!(report.cleanup_finished_us.is_some());
}

#[test]
#[ignore = "requires the same-source worker and native witness in a disposable Linux VM"]
fn syscall_denials_and_address_bound_reap_then_fresh_worker_recovers() {
    let worker = PathBuf::from(std::env::var_os("EKDYS_TEST_LINUX_WORKER").unwrap());
    let witness = PathBuf::from(std::env::var_os("EKDYS_TEST_LINUX_WITNESS").unwrap());
    let call = |command, input: &str| {
        let mut report = ExecutionReport::default();
        let result = execute(
            command,
            "globalThis.handle = x => x;",
            input,
            Duration::from_secs(1),
            &Cancellation::default(),
            &mut report,
        );
        assert!(report.cleanup_finished_us.is_some(), "{result:?}");
        (result, report)
    };
    let fresh = || {
        let (result, _) = call(WorkerCommand::new(&worker), "{\"fresh\":true}");
        assert_eq!(result.unwrap(), "{\"fresh\":true}");
    };
    fresh();
    for operation in [
        "read",
        "create",
        "unlink",
        "rename",
        "symlink",
        "directory",
        "chdir",
        "connect",
        "listen",
        "unix-ipc",
        "execute",
        "self-execute",
        "parent-signal",
        "parent-memory",
        "device",
        "shared-memory",
        "duplicate-channel",
        "restore-dumpable",
        "thread",
        "session",
        "raise-limits",
        "clear-parent",
        "memory",
        "echo",
    ] {
        if !matches!(operation, "memory" | "echo") {
            // Independently require the kernel's SIGSYS. An arbitrary fixture
            // failure or unsupported operation cannot satisfy this denial.
            let (mut input, peer) = UnixStream::pair().unwrap();
            let mut command = Command::new(&witness);
            command
                .stdin(Stdio::from(OwnedFd::from(peer.try_clone().unwrap())))
                .stdout(Stdio::from(OwnedFd::from(peer)))
                .stderr(Stdio::null());
            let mut child = command.spawn().unwrap();
            drop(command);
            let frame = format!(
                "{{\"protocolVersion\":1,\"mode\":\"call\",\"source\":\"\",\"input\":\"\\\"{operation}\\\"\"}}"
            );
            input
                .write_all(&(frame.len() as u32).to_be_bytes())
                .unwrap();
            input.write_all(frame.as_bytes()).unwrap();
            drop(input);
            let deadline = Instant::now() + Duration::from_secs(1);
            let status = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break status;
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    child.wait().unwrap();
                    panic!("native denial timed out: {operation}");
                }
                thread::sleep(Duration::from_millis(1));
            };
            assert_eq!(status.signal(), Some(31), "{operation}: {status}");
        }
        let command = WorkerCommand::new(&witness);
        let (result, report) = call(command, &format!("\"{operation}\""));
        match operation {
            "memory" => assert_eq!(result.unwrap(), "\"memory_bound\""),
            "echo" => assert_eq!(result.unwrap(), "\"channel_ok\""),
            _ => assert_eq!(result, Err(ExecutorError::WorkerExited), "{operation}"),
        }
        assert!(report.worker_exited_us.is_some(), "{operation}");
        fresh();
    }
    assert_eq!(std::fs::read("/tmp/marker").unwrap(), b"synthetic\n");
    assert!(!std::path::Path::new("/tmp/created").exists());
    assert!(!std::path::Path::new("/tmp/renamed").exists());
    assert!(!std::path::Path::new("/tmp/link").exists());
    assert!(!std::path::Path::new("/tmp/created-dir").exists());
    for (source, expected) in [
        (
            "globalThis.handle = () => { throw Error('synthetic'); };",
            "script_execution",
        ),
        (
            "globalThis.handle = () => Promise.resolve(null);",
            "async_unsupported",
        ),
        (
            "globalThis.handle = () => { while (true) {} };",
            "deadline_exceeded",
        ),
    ] {
        let mut report = ExecutionReport::default();
        assert_eq!(
            execute(
                WorkerCommand::new(&worker),
                source,
                "null",
                Duration::from_secs(1),
                &Cancellation::default(),
                &mut report,
            ),
            Err(ExecutorError::Runtime(expected)),
        );
        assert!(report.cleanup_finished_us.is_some());
        fresh();
    }
}

#[test]
#[ignore = "requires the same-source worker and native witness in a disposable Linux VM"]
fn launcher_death_kills_waiting_and_computing_workers_then_fresh_calls_recover() {
    use nix::{
        errno::Errno,
        sys::{
            prctl,
            signal::{Signal, kill},
            wait::{WaitPidFlag, WaitStatus, waitpid},
        },
        unistd::Pid,
    };

    struct Orphan(Pid);
    impl Orphan {
        fn wait(&mut self) -> Option<WaitStatus> {
            match waitpid(self.0, Some(WaitPidFlag::WNOHANG)) {
                Ok(WaitStatus::StillAlive) | Err(Errno::ECHILD) => None,
                Ok(status) => {
                    self.0 = Pid::from_raw(0);
                    Some(status)
                }
                Err(error) => panic!("orphan wait: {error}"),
            }
        }
    }
    impl Drop for Orphan {
        fn drop(&mut self) {
            if self.0.as_raw() > 0 {
                let _ = kill(self.0, Signal::SIGKILL);
                let _ = waitpid(self.0, None);
            }
        }
    }
    struct Subreaper(bool);
    impl Drop for Subreaper {
        fn drop(&mut self) {
            prctl::set_child_subreaper(self.0).unwrap();
        }
    }
    let original = prctl::get_child_subreaper().unwrap();
    prctl::set_child_subreaper(true).unwrap();
    let _subreaper = Subreaper(original);
    let worker = PathBuf::from(std::env::var_os("EKDYS_TEST_LINUX_WORKER").unwrap());
    let witness = PathBuf::from(std::env::var_os("EKDYS_TEST_LINUX_WITNESS").unwrap());
    for (program, mode) in [(&worker, "waiting"), (&witness, "compute")] {
        let (reader, writer) = UnixStream::pair().unwrap();
        reader
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut command = Command::new(&witness);
        command
            .args(["--parent", program.to_str().unwrap(), mode])
            .stdin(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .stderr(Stdio::inherit());
        let mut parent = command.spawn().unwrap();
        drop(command);
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut orphan = Orphan(Pid::from_raw(line.trim().parse::<i32>().unwrap()));
        let deadline = Instant::now() + Duration::from_secs(1);
        if mode == "compute" {
            line.clear();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line, "ready\n");
        } else {
            loop {
                let status = std::fs::read_to_string(format!("/proc/{}/status", orphan.0)).unwrap();
                if status.lines().any(|line| line == "Seccomp:\t2") {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "worker did not reach the production filter"
                );
                thread::sleep(Duration::from_millis(1));
            }
        }
        // Stop the worker before killing its launcher: pipe EOF, VM timeout and
        // CPU limits cannot explain its death while it remains stopped.
        kill(orphan.0, Signal::SIGSTOP).unwrap();
        loop {
            let status = std::fs::read_to_string(format!("/proc/{}/status", orphan.0)).unwrap();
            if status.lines().any(|line| line.starts_with("State:\tT")) {
                break;
            }
            assert!(Instant::now() < deadline, "worker did not stop");
            thread::sleep(Duration::from_millis(1));
        }
        parent.kill().unwrap();
        assert_eq!(
            parent.wait().unwrap().signal(),
            Some(Signal::SIGKILL as i32)
        );
        let deadline = Instant::now() + Duration::from_secs(1);
        let status = loop {
            if let Some(status) = orphan.wait() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "worker survived launcher death: {mode}"
            );
            thread::sleep(Duration::from_millis(1));
        };
        assert!(
            matches!(status, WaitStatus::Signaled(_, Signal::SIGKILL, _)),
            "{status:?}"
        );
        let result = execute(
            WorkerCommand::new(&worker),
            "globalThis.handle = x => x;",
            "null",
            Duration::from_secs(1),
            &Cancellation::default(),
            &mut ExecutionReport::default(),
        );
        assert_eq!(result.unwrap(), "null");
    }
    // A descriptor created by another process cannot bind a new launcher's
    // lifetime. Reject before consuming a request rather than trusting that PID.
    let (channel, peer) = UnixStream::pair().unwrap();
    let mut command = Command::new(&witness);
    command
        .args(["--parent", worker.to_str().unwrap(), "forwarded"])
        .stdin(Stdio::from(OwnedFd::from(peer)))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut parent = command.spawn().unwrap();
    drop(command);
    assert_eq!(
        parent.wait().unwrap().code(),
        Some(i32::from(ekdys_executor::WORKER_LIMITS_EXIT_CODE))
    );
    drop(channel);
}
