//! Real worker admission: no frame is sent until its endpoints are accepted.
#[cfg(target_os = "macos")]
use ekdys_executor::{Cancellation, ExecutionReport, WorkerCommand};
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Owner(Option<Child>);

impl Owner {
    fn finish(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        let deadline = Instant::now() + Duration::from_secs(1);
        let child = self.0.as_mut().unwrap();
        while Instant::now() < deadline {
            if let Some(status) = child.try_wait()? {
                self.0.take();
                return Ok(Some(status));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        child.kill()?;
        child.wait()?;
        self.0.take();
        Ok(None)
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(target_os = "macos")]
pub fn rejects_inherited_descriptor(
    worker: &Path,
    descriptor: std::os::fd::BorrowedFd<'_>,
    minimum: i32,
) {
    use nix::fcntl::{FcntlArg, fcntl};
    // This helper runs only in a separately supervised, exact test process.
    // F_DUPFD creates the one deliberately inheritable FD, owned until spawn.
    struct Inherited(i32);
    impl Drop for Inherited {
        fn drop(&mut self) {
            let _ = nix::unistd::close(self.0);
        }
    }
    let inherited = Inherited(fcntl(descriptor, FcntlArg::F_DUPFD(minimum)).unwrap());
    let (mut channel, peer) = UnixStream::pair().unwrap();
    let mut command = Command::new(worker);
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::from(OwnedFd::from(peer.try_clone().unwrap())))
        .stdout(Stdio::from(OwnedFd::from(peer)))
        .stderr(Stdio::null());
    let mut owner = Owner(Some(command.spawn().unwrap()));
    drop(command);
    drop(inherited);
    let status = owner.finish().unwrap();
    channel.set_nonblocking(true).unwrap();
    let eof = channel.read(&mut [0; 1]);
    assert_eq!(status.and_then(|s| s.code()), Some(78), "FD >= {minimum}");
    assert_eq!(eof.unwrap(), 0);
}

#[cfg(target_os = "macos")]
pub fn rejects_redirected_endpoints_and_recovers(worker: &Path) {
    // Deliberately invalid stdio endpoints belong to a dedicated single-thread
    // process. Parallel library tests must not share their preparation, spawn
    // and immediate EOF observations with this negative admission fixture.
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(REDIRECTED_ARGUMENTS)
        .env_clear()
        .env(REDIRECTED_WORKER, worker);
    let (output, timed_out) = crate::process::run(command, false, false).unwrap();
    assert!(!timed_out && output.status.success(), "{output:?}");
}

#[cfg(target_os = "macos")]
const REDIRECTED_ARGUMENTS: [&str; 5] = [
    "--ignored",
    "--exact",
    "macos_redirected_channel_child",
    "--test-threads=1",
    "--nocapture",
];
#[cfg(target_os = "macos")]
const REDIRECTED_WORKER: &str = "EKDYS_TEST_REDIRECTED_WORKER";

#[cfg(target_os = "macos")]
pub fn redirected_child() {
    assert_eq!(
        std::env::args().skip(1).collect::<Vec<_>>(),
        REDIRECTED_ARGUMENTS
    );
    let worker = std::path::PathBuf::from(std::env::var_os(REDIRECTED_WORKER).unwrap());
    assert!(worker.is_absolute() && worker.is_file());
    check_redirected_endpoints(&worker);
}

#[cfg(target_os = "macos")]
fn check_redirected_endpoints(worker: &Path) {
    // All side endpoints are synthetic, locally owned and never carry secrets.
    for mode in [
        "output-other-socket",
        "output-null",
        "input-null",
        "error-socket",
    ] {
        let (mut channel, peer) = UnixStream::pair().unwrap();
        let (mut other, other_peer) = UnixStream::pair().unwrap();
        let input = if mode == "input-null" {
            Stdio::null()
        } else {
            Stdio::from(OwnedFd::from(peer.try_clone().unwrap()))
        };
        let output = match mode {
            "output-null" => Stdio::null(),
            "output-other-socket" => Stdio::from(OwnedFd::from(other_peer.try_clone().unwrap())),
            _ => Stdio::from(OwnedFd::from(peer.try_clone().unwrap())),
        };
        let error = if mode == "error-socket" {
            Stdio::from(OwnedFd::from(other_peer.try_clone().unwrap()))
        } else {
            Stdio::null()
        };
        let mut command = Command::new(worker);
        command
            .env_clear()
            .current_dir("/")
            .stdin(input)
            .stdout(output)
            .stderr(error);
        let mut owner = Owner(Some(command.spawn().unwrap()));
        drop(command);
        drop(peer);
        drop(other_peer);
        // Keep both parent endpoints open and send no bytes: refusal must be
        // admission, not EOF, invalid JSON or a completed business operation.
        let status = owner.finish().unwrap();
        channel.set_nonblocking(true).unwrap();
        other.set_nonblocking(true).unwrap();
        let primary_eof = channel.read(&mut [0; 1]);
        let other_eof = other.read(&mut [0; 1]);
        drop(channel);
        drop(other);
        assert_eq!(status.and_then(|s| s.code()), Some(78), "{mode}");
        assert_eq!(
            primary_eof.unwrap(),
            0,
            "{mode}: unexpected protocol output"
        );
        assert_eq!(
            other_eof.unwrap(),
            0,
            "{mode}: unexpected redirected output"
        );

        let mut report = ExecutionReport::default();
        let output = ekdys_executor::execute(
            WorkerCommand::new(worker),
            "globalThis.handle = x => x;",
            "17",
            Duration::from_secs(1),
            &Cancellation::default(),
            &mut report,
        )
        .unwrap();
        assert_eq!(output, "17");
        assert!(report.worker.is_some() && report.cleanup_finished_us.is_some());
    }
}

pub fn rejects_invalid_frame(worker: &Path, frame: &[u8]) {
    // Keep this raw protocol probe inside the shared launch admission; unlike
    // the production Darwin spawn it has no default-deny FD inheritance flag.
    let (mut channel, mut owner) = ekdys_executor::with_launch(
        None,
        || Ok(()),
        io::Error::other("test launch admission unavailable"),
        || {
            let (channel, peer) = UnixStream::pair()?;
            channel.set_write_timeout(Some(Duration::from_secs(1)))?;
            let mut command = Command::new(worker);
            command
                .env_clear()
                .current_dir("/")
                .stdin(Stdio::from(OwnedFd::from(peer.try_clone()?)))
                .stdout(Stdio::from(OwnedFd::from(peer)))
                .stderr(Stdio::null());
            let owner = Owner(Some(command.spawn()?));
            drop(command);
            Ok((channel, owner))
        },
    )
    .unwrap();
    let written = channel.write_all(frame);
    let shutdown = channel.shutdown(Shutdown::Write);
    let status = owner.finish().unwrap();
    channel.set_nonblocking(true).unwrap();
    let output = channel.read(&mut [0; 1]);
    drop(channel);
    written.unwrap();
    shutdown.unwrap();
    assert_eq!(
        status.and_then(|s| s.code()),
        Some(1),
        "invalid {}-byte frame: worker status {status:?}",
        frame.len(),
    );
    assert_eq!(output.unwrap(), 0, "invalid request must not deliver data");
}
