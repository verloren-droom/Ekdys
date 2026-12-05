use super::*;
use crate::{Cancellation, DeadlineStage};
use nix::{
    fcntl::{FcntlArg, FdFlag, fcntl},
    sys::stat::fstat,
};
use std::{
    fs,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(5);
const SOURCE: &str = "globalThis.handle = input => input;";
const CHILD: &str = "EKDYS_EXECUTOR_LAUNCH_TEST_CHILD";

fn isolated(test: &str, journey: impl FnOnce()) {
    if std::env::var_os(CHILD).as_deref() == Some(std::ffi::OsStr::new(test)) {
        journey();
        return;
    }
    // Other unit tests deliberately spawn unmanaged synthetic children. Keep
    // this modeled inheritable-FD window out of their parallel test process.
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, test)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated launch journey failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-launch-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create launch fixture directory: {error}"),
            }
        }
    }

    fn command(&self, mode: &str, name: &str) -> WorkerCommand {
        static PYTHON: OnceLock<PathBuf> = OnceLock::new();
        let python = PYTHON.get_or_init(|| {
            let output = Command::new("python3")
                .args(["-c", "import sys; print(sys.executable)"])
                .output()
                .unwrap();
            assert!(output.status.success());
            PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
        });
        assert!(python.is_absolute());
        let mut command = WorkerCommand::new(python);
        command
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/worker.py"))
            .arg(mode)
            .arg(self.0.join(name));
        command
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Completed {
    result: Result<String, ExecutorError>,
    report: DeadlineReport,
    execution: ExecutionReport,
    released: bool,
}

fn complete(
    command: WorkerCommand,
    timeout: Duration,
    cancellation: &dyn CancellationSignal,
    channel: impl FnOnce() -> io::Result<(UnixStream, UnixStream)>,
) -> Completed {
    let started = Instant::now();
    let deadline = started + timeout;
    let frame =
        super::super::protocol::encode_request(SOURCE.into(), "null", crate::InvocationMode::Call)
            .unwrap();
    let mut report = DeadlineReport {
        stage: DeadlineStage::BeforeSpawn,
        elapsed_ms: 0,
        spawn_started_ms: None,
        spawn_finished_ms: None,
        request_frame_bytes: frame.len(),
        request_written: 0,
        response_received: 0,
        response_frame_bytes: None,
        response_eof: false,
        worker_exited: false,
    };
    let mut execution = ExecutionReport::default();
    let (result, released) = match start(
        command,
        started,
        deadline,
        cancellation,
        &mut report,
        &mut execution,
        channel,
    ) {
        Ok(mut worker) => {
            report.stage = DeadlineStage::Exchange;
            let result = worker.exchange(
                (&frame, &[]),
                started,
                deadline,
                cancellation,
                &mut report,
                &mut execution,
            );
            let cleanup = worker.cleanup();
            let released = worker.child.is_none() && worker.socket.is_none();
            (cleanup.and(result), released)
        }
        Err(error) => (Err(error), true),
    };
    execution.elapsed_us = Some(microseconds(started.elapsed()));
    Completed {
        result,
        report,
        execution,
        released,
    }
}

struct Running {
    cancellation: Cancellation,
    release: Option<SyncSender<()>>,
    result: Receiver<Completed>,
    handle: Option<JoinHandle<()>>,
}

impl Running {
    fn new(
        command: WorkerCommand,
        release: Option<SyncSender<()>>,
        channel: impl FnOnce() -> io::Result<(UnixStream, UnixStream)> + Send + 'static,
    ) -> Self {
        Self::controlled(command, WAIT, release, channel, |_| {})
    }

    fn controlled(
        command: WorkerCommand,
        timeout: Duration,
        release: Option<SyncSender<()>>,
        channel: impl FnOnce() -> io::Result<(UnixStream, UnixStream)> + Send + 'static,
        observation: impl Fn(&Cancellation) + Send + 'static,
    ) -> Self {
        let cancellation = Cancellation::default();
        let observed = cancellation.clone();
        let (result_tx, result) = mpsc::sync_channel(1);
        let handle = thread::spawn(move || {
            let signal = || {
                observation(&observed);
                observed.is_cancelled()
            };
            let completed = complete(command, timeout, &signal, channel);
            let _ = result_tx.send(completed);
        });
        Self {
            cancellation,
            release,
            result,
            handle: Some(handle),
        }
    }

    fn release(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.try_send(());
        }
    }

    fn receive(&self) -> Completed {
        self.result.recv_timeout(WAIT).unwrap()
    }

    fn finish(&mut self, completed: Option<Completed>) -> Completed {
        let completed = completed.unwrap_or_else(|| self.receive());
        self.handle.take().unwrap().join().unwrap();
        completed
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.release();
        self.cancellation.cancel();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct HeldExclusive {
    release: Option<SyncSender<()>>,
    handle: Option<JoinHandle<Result<(), ()>>>,
}

impl HeldExclusive {
    fn new() -> Self {
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let handle = thread::spawn(move || {
            crate::with_launch(
                Some(Instant::now() + WAIT),
                || Ok(()),
                (),
                || {
                    entered_tx.send(()).map_err(|_| ())?;
                    release_rx.recv_timeout(WAIT).map_err(|_| ())
                },
            )
        });
        let held = Self {
            release: Some(release_tx),
            handle: Some(handle),
        };
        entered_rx.recv_timeout(WAIT).unwrap();
        held
    }

    fn finish(mut self) {
        self.release.take().unwrap().send(()).unwrap();
        self.handle.take().unwrap().join().unwrap().unwrap();
    }
}

impl Drop for HeldExclusive {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.try_send(());
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn accepted(completed: &Completed) -> &str {
    let output = completed.result.as_ref().unwrap();
    assert!(completed.report.response_eof && completed.report.worker_exited);
    assert_eq!(
        completed.report.response_frame_bytes,
        Some(completed.report.response_received)
    );
    assert_eq!(
        completed.report.request_written,
        completed.report.request_frame_bytes
    );
    assert!(completed.execution.response_complete_us.is_some());
    assert!(completed.execution.response_eof_us.is_some());
    assert!(completed.execution.worker_exited_us.is_some());
    assert!(completed.execution.validation_finished_us.is_some());
    assert!(completed.released);
    output
}

fn recovers(directory: &Directory) {
    let mut execution = ExecutionReport::default();
    assert_eq!(
        crate::execute(
            directory.command("echo", "recovered.pid"),
            SOURCE,
            "null",
            WAIT,
            &Cancellation::default(),
            &mut execution,
        )
        .unwrap(),
        "null"
    );
    assert!(execution.response_eof_us.is_some());
    assert!(execution.worker_exited_us.is_some());
    assert!(execution.validation_finished_us.is_some());
    assert!(execution.cleanup_finished_us.is_some());
}

#[test]
fn child_starts_at_root_before_its_entry_and_parent_directory_is_preserved() {
    isolated(
        "unix::launch::tests::child_starts_at_root_before_its_entry_and_parent_directory_is_preserved",
        || {
            // Change cwd only in this separately supervised exact-test child.
            let directory = Directory::new();
            let previous = std::env::current_dir().unwrap();
            std::env::set_current_dir(&directory.0).unwrap();
            let inherited = std::env::current_dir().unwrap();
            assert_ne!(inherited, Path::new("/"));
            let completed = complete(
                directory.command("initial-directory", "directory.pid"),
                WAIT,
                &Cancellation::default(),
                UnixStream::pair,
            );
            let parent_after = std::env::current_dir().unwrap();
            let failed = complete(
                WorkerCommand::new(directory.0.join("missing-worker")),
                WAIT,
                &Cancellation::default(),
                UnixStream::pair,
            );
            let parent_after_failure = std::env::current_dir().unwrap();
            recovers(&directory);
            std::env::set_current_dir(previous).unwrap();
            assert_eq!(accepted(&completed), r#""/""#);
            assert_eq!(parent_after, inherited);
            assert_eq!(parent_after_failure, inherited);
            assert_eq!(failed.result, Err(ExecutorError::Spawn));
            assert!(failed.released);
        },
    );
}

#[test]
fn concurrent_launch_does_not_inherit_another_calls_unfinished_channel() {
    isolated(
        "unix::launch::tests::concurrent_launch_does_not_inherit_another_calls_unfinished_channel",
        || {
            let directory = Directory::new();
            let (window_tx, window_rx) = mpsc::sync_channel(1);
            let (release_tx, release_rx) = mpsc::sync_channel(1);
            let mut first = Running::new(
                directory.command("echo", "first.pid"),
                Some(release_tx),
                move || {
                    let (socket, peer) = UnixStream::pair()?;
                    let identity = fstat(&peer).map_err(io::Error::other)?;
                    // Model socketpair returning before the platform's later
                    // FIOCLEX calls. Only this synthetic channel is inheritable.
                    fcntl(&peer, FcntlArg::F_SETFD(FdFlag::empty())).map_err(io::Error::other)?;
                    window_tx
                        .send((peer.as_raw_fd(), identity.st_dev, identity.st_ino))
                        .map_err(io::Error::other)?;
                    let resumed = release_rx.recv_timeout(WAIT);
                    fcntl(&peer, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))
                        .map_err(io::Error::other)?;
                    resumed.map_err(io::Error::other)?;
                    Ok((socket, peer))
                },
            );
            let (descriptor, device, inode) = window_rx.recv_timeout(WAIT).unwrap();
            let mut command = directory.command("inherited-channel", "second.pid");
            command.args([
                descriptor.to_string(),
                device.to_string(),
                inode.to_string(),
            ]);
            let (entered_tx, entered_rx) = mpsc::sync_channel(1);
            let mut second = Running::new(command, None, move || {
                let channel = UnixStream::pair()?;
                entered_tx.send(()).map_err(io::Error::other)?;
                Ok(channel)
            });
            // If the second launch enters the held window, finish its real
            // worker while the first peer is still inheritable. Otherwise the
            // timeout only releases orchestration; the FD probe decides pass.
            let early = entered_rx
                .recv_timeout(Duration::from_secs(1))
                .ok()
                .map(|()| second.receive());
            let concurrent_preparation = early.is_some();

            // An ordinary std spawn must wait for the first descriptor setup
            // to restore CLOEXEC. Its actual process then probes that same FD.
            let mut inherited_probe = Command::new(directory.command("echo", "unused.pid").program);
            inherited_probe
                .args(["-c", "import os,sys,json\ntry:\n s=os.fstat(int(sys.argv[1])); inherited=(s.st_dev,s.st_ino)==(int(sys.argv[2]),int(sys.argv[3]))\nexcept OSError:\n inherited=False\nprint(json.dumps({'inherited':inherited}))"])
                .args([descriptor.to_string(), device.to_string(), inode.to_string()])
                .env_clear().current_dir("/")
                .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            let (checked_tx, checked_rx) = mpsc::sync_channel(1);
            let (spawned_tx, spawned_rx) = mpsc::sync_channel(1);
            let exclusive = thread::spawn(move || {
                let deadline = Instant::now() + WAIT;
                let child = crate::with_launch(
                    Some(deadline),
                    || {
                        let _ = checked_tx.try_send(());
                        if Instant::now() < deadline {
                            Ok(())
                        } else {
                            Err(io::Error::other("test launch deadline"))
                        }
                    },
                    io::Error::other("test launch unavailable"),
                    || {
                        let _ = spawned_tx.try_send(());
                        inherited_probe.spawn()
                    },
                )?;
                child.wait_with_output()
            });
            let checked = checked_rx.recv_timeout(WAIT);
            let crossed_setup = spawned_rx.recv_timeout(Duration::from_millis(60)).is_ok();
            // Once that writer declares intent, later shared setups must stop
            // at their own deadline instead of continually bypassing it.
            let late_created = AtomicBool::new(false);
            let deferred = complete(
                directory.command("echo", "deferred.pid"),
                Duration::from_millis(60),
                &Cancellation::default(),
                || {
                    late_created.store(true, Ordering::Release);
                    UnixStream::pair()
                },
            );
            first.release();
            let first = first.finish(None);
            let second = second.finish(early);
            let exclusive = exclusive.join().unwrap().unwrap();
            checked.unwrap();
            assert!(matches!(
                deferred.result,
                Err(ExecutorError::DeadlineExceeded(DeadlineReport {
                    stage: DeadlineStage::BeforeSpawn,
                    ..
                }))
            ));
            assert!(!late_created.load(Ordering::Acquire));
            assert!(!directory.0.join("deferred.pid").exists());
            assert!(
                !crossed_setup,
                "an inheriting std spawn crossed shared FD preparation"
            );
            assert!(exclusive.status.success());
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&exclusive.stdout).unwrap(),
                serde_json::json!({"inherited":false})
            );
            #[cfg(target_os = "macos")]
            assert!(
                concurrent_preparation,
                "a default-deny worker could not prepare and finish during another FD setup"
            );
            #[cfg(not(target_os = "macos"))]
            assert!(!concurrent_preparation);
            assert_eq!(accepted(&first), "null");
            assert_eq!(
                ekdys_core::parse_json(accepted(&second)).unwrap(),
                serde_json::json!({"inherited": false})
            );
            recovers(&directory);
        },
    );
}

#[test]
fn shared_setup_panic_preserves_fail_closed_poison_for_both_modes() {
    isolated(
        "unix::launch::tests::shared_setup_panic_preserves_fail_closed_poison_for_both_modes",
        || {
            let failed = std::panic::catch_unwind(|| {
                crate::with_descriptor_setup(
                    None,
                    || Ok(()),
                    (),
                    || -> Result<(), ()> {
                        let _channel = UnixStream::pair().unwrap();
                        panic!("synthetic shared descriptor setup panic")
                    },
                )
            });
            assert!(failed.is_err());
            let entered = AtomicBool::new(false);
            let rejected = crate::with_descriptor_setup(
                None,
                || Ok(()),
                (),
                || {
                    entered.store(true, Ordering::Release);
                    Ok(())
                },
            );
            assert_eq!(rejected, Err(()));
            let rejected = crate::with_launch(
                None,
                || Ok(()),
                (),
                || {
                    entered.store(true, Ordering::Release);
                    Ok(())
                },
            );
            assert_eq!(rejected, Err(()));
            assert!(!entered.load(Ordering::Acquire));
        },
    );
}

#[test]
fn waiting_launch_stops_before_channel_or_child_then_a_fresh_call_recovers() {
    isolated(
        "unix::launch::tests::waiting_launch_stops_before_channel_or_child_then_a_fresh_call_recovers",
        || {
            let directory = Directory::new();
            for cancel in [true, false] {
                let first = HeldExclusive::new();
                let channel_created = std::sync::Arc::new(AtomicBool::new(false));
                let created = std::sync::Arc::clone(&channel_created);
                let (checked_tx, checked_rx) = mpsc::sync_channel(1);
                let timeout = if cancel {
                    WAIT
                } else {
                    Duration::from_millis(60)
                };
                let mut waiting = Running::controlled(
                    directory.command("echo", "stopped.pid"),
                    timeout,
                    None,
                    move || {
                        created.store(true, Ordering::Release);
                        UnixStream::pair()
                    },
                    move |_| {
                        let _ = checked_tx.try_send(());
                    },
                );
                checked_rx.recv_timeout(WAIT).unwrap();
                if cancel {
                    waiting.cancellation.cancel();
                }
                let stopped = waiting.finish(None);
                first.finish();
                if cancel {
                    assert_eq!(stopped.result, Err(ExecutorError::Cancelled));
                } else {
                    let ExecutorError::DeadlineExceeded(report) = stopped.result.unwrap_err()
                    else {
                        panic!("waiting launch lost its original deadline report")
                    };
                    assert_eq!(report.stage, DeadlineStage::BeforeSpawn);
                    assert_eq!(report.spawn_started_ms, None);
                    assert_eq!(report.spawn_finished_ms, None);
                }
                assert!(!channel_created.load(Ordering::Acquire));
                assert_eq!(stopped.execution.spawn_started_us, None);
                assert_eq!(stopped.execution.spawn_finished_us, None);
                assert!(stopped.released);
                assert!(!directory.0.join("stopped.pid").exists());
            }
            recovers(&directory);
        },
    );
}

#[cfg(target_os = "macos")]
#[test]
fn raw_spawn_rejects_explicit_inheritance_and_finishes_while_another_owner_holds_the_gate() {
    isolated(
        "unix::launch::tests::raw_spawn_rejects_explicit_inheritance_and_finishes_while_another_owner_holds_the_gate",
        || {
            let directory = Directory::new();
            let (_socket, peer) = UnixStream::pair().unwrap();
            let identity = fstat(&peer).unwrap();
            fcntl(&peer, FcntlArg::F_SETFD(FdFlag::empty())).unwrap();
            let mut command = directory.command("inherited-channel", "direct.pid");
            command.args([
                peer.as_raw_fd().to_string(),
                identity.st_dev.to_string(),
                identity.st_ino.to_string(),
            ]);
            let (prepared_tx, prepared_rx) = mpsc::sync_channel(1);
            let (release_tx, release_rx) = mpsc::sync_channel(1);
            let observations = std::sync::atomic::AtomicUsize::new(0);
            let mut running = Running::controlled(
                command,
                WAIT,
                Some(release_tx),
                UnixStream::pair,
                move |_| {
                    // complete() enters start directly: its second control
                    // observation is after preparation, immediately before spawn.
                    if observations.fetch_add(1, Ordering::Relaxed) == 1 {
                        prepared_tx.send(()).unwrap();
                        release_rx.recv_timeout(WAIT).unwrap();
                    }
                },
            );
            prepared_rx.recv_timeout(WAIT).unwrap();
            let acquire_deadline = Instant::now() + Duration::from_millis(100);
            let completed = crate::with_launch(
                Some(acquire_deadline),
                || {
                    if Instant::now() < acquire_deadline {
                        Ok(())
                    } else {
                        Err(())
                    }
                },
                (),
                || {
                    // The real spawn, exchange, EOF, exit and cleanup must all
                    // finish while this separate owner still holds the gate.
                    running.release();
                    Ok(running.receive())
                },
            );
            running.release();
            let gate_was_available = completed.is_ok();
            let completed = running.finish(completed.ok());
            assert!(
                gate_was_available,
                "raw spawn retained the descriptor-preparation gate"
            );
            assert_eq!(
                ekdys_core::parse_json(accepted(&completed)).unwrap(),
                serde_json::json!({"inherited": false})
            );
            drop(peer);
            recovers(&directory);
        },
    );
}

#[cfg(target_os = "macos")]
#[test]
fn missing_standard_descriptors_preserve_the_worker_channel_and_return_parent_slots() {
    use nix::{
        errno::Errno,
        unistd::{close, dup2_stderr, dup2_stdin, dup2_stdout},
    };
    use std::os::fd::{AsFd, OwnedFd};

    fn standard_flags() -> [nix::Result<i32>; 3] {
        [
            fcntl(io::stdin().as_fd(), FcntlArg::F_GETFD),
            fcntl(io::stdout().as_fd(), FcntlArg::F_GETFD),
            fcntl(io::stderr().as_fd(), FcntlArg::F_GETFD),
        ]
    }

    struct SavedStdio {
        descriptors: [OwnedFd; 3],
        flags: [FdFlag; 3],
        active: bool,
    }

    impl SavedStdio {
        fn new() -> Self {
            let flags = standard_flags().map(|result| FdFlag::from_bits_retain(result.unwrap()));
            // These safe duplicates are CLOEXEC and >= 3 even when they are
            // later used to restore a temporarily closed standard descriptor.
            let descriptors = [
                io::stdin().as_fd().try_clone_to_owned().unwrap(),
                io::stdout().as_fd().try_clone_to_owned().unwrap(),
                io::stderr().as_fd().try_clone_to_owned().unwrap(),
            ];
            assert!(descriptors.iter().all(|fd| fd.as_raw_fd() >= 3));
            Self {
                descriptors,
                flags,
                active: true,
            }
        }

        fn restore(&mut self) -> nix::Result<()> {
            // Evaluate every restoration before reporting any failure. A
            // failed explicit restoration remains active for the Drop retry.
            let descriptors = [
                dup2_stdin(&self.descriptors[0]),
                dup2_stdout(&self.descriptors[1]),
                dup2_stderr(&self.descriptors[2]),
            ];
            for result in descriptors {
                result?;
            }
            let flags = [
                fcntl(io::stdin().as_fd(), FcntlArg::F_SETFD(self.flags[0])),
                fcntl(io::stdout().as_fd(), FcntlArg::F_SETFD(self.flags[1])),
                fcntl(io::stderr().as_fd(), FcntlArg::F_SETFD(self.flags[2])),
            ];
            for result in flags {
                result?;
            }
            self.active = false;
            Ok(())
        }
    }

    impl Drop for SavedStdio {
        fn drop(&mut self) {
            if self.active {
                let _ = self.restore();
            }
        }
    }

    isolated(
        "unix::launch::tests::missing_standard_descriptors_preserve_the_worker_channel_and_return_parent_slots",
        || {
            let directory = Directory::new();
            for mask in 1_u8..=7 {
                // Resolve Python and build argv before standard descriptors
                // are closed. Only this isolated child's test thread changes
                // 0/1/2, and complete() explicitly reaps its worker first.
                let command = directory.command("echo", &format!("low-stdio-{mask}.pid"));
                let mut saved = SavedStdio::new();
                let expected_flags = saved.flags.map(|flags| Ok(flags.bits()));
                let completed = (|| {
                    for descriptor in 0..3 {
                        if mask & (1 << descriptor) != 0 {
                            close(descriptor)?;
                        }
                    }
                    Ok::<_, Errno>(complete(
                        command,
                        WAIT,
                        &Cancellation::default(),
                        UnixStream::pair,
                    ))
                })();
                // Record failures while slots are closed, then restore before
                // any assertion or recovery launch can write through stdio.
                let returned = standard_flags();
                let restored = saved.restore();
                restored.unwrap();
                assert_eq!(standard_flags(), expected_flags);
                for (descriptor, observed) in returned.into_iter().enumerate() {
                    if mask & (1 << descriptor) != 0 {
                        assert_eq!(
                            observed,
                            Err(Errno::EBADF),
                            "parent stdio slot {descriptor} was retained for mask {mask:03b}"
                        );
                    }
                }
                let completed = completed.unwrap();
                assert_eq!(accepted(&completed), "null", "stdio mask {mask:03b}");
                recovers(&directory);
            }
        },
    );
}
