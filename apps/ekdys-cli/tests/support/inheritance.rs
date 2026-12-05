//! Keep intentional non-CLOEXEC descriptors outside the shared test process.
use ekdys_executor::{Cancellation, ExecutionReport, WorkerCommand};
use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::{
        fd::AsFd,
        unix::{fs::OpenOptionsExt, net::UnixStream},
    },
    path::Path,
    process::Command,
    time::Duration,
};

const CHILD: &str = "macos_inherited_descriptor_child";
const ARGUMENTS: [&str; 5] = [
    "--ignored",
    "--exact",
    CHILD,
    "--test-threads=1",
    "--nocapture",
];
const WORKER: &str = "EKDYS_TEST_INHERITED_WORKER";

pub fn check(worker: &Path) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(ARGUMENTS).env_clear().env(WORKER, worker);
    let (output, timed_out) = crate::process::run(command, false, false).unwrap();
    assert!(!timed_out && output.status.success(), "{output:?}");
}

pub fn child() {
    assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), ARGUMENTS);
    let worker = std::path::PathBuf::from(std::env::var_os(WORKER).unwrap());
    assert!(worker.is_absolute() && worker.is_file());
    for minimum in [3, 64] {
        let path =
            std::env::temp_dir().join(format!("ekdys-inherited-{}-{minimum}", std::process::id()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let observer = File::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        file.try_lock().unwrap();
        crate::channel::rejects_inherited_descriptor(&worker, file.as_fd(), minimum);
        drop(file);
        observer.try_lock().unwrap();
        drop(observer);
        recover(&worker);

        let (socket, mut peer) = UnixStream::pair().unwrap();
        peer.set_nonblocking(true).unwrap();
        crate::channel::rejects_inherited_descriptor(&worker, socket.as_fd(), minimum);
        drop(socket);
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
        drop(peer);
        recover(&worker);

        let (read, write) = nix::unistd::pipe().unwrap();
        for descriptor in [&read, &write] {
            fcntl(descriptor, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).unwrap();
        }
        fcntl(&read, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
        crate::channel::rejects_inherited_descriptor(&worker, write.as_fd(), minimum);
        drop(write);
        assert_eq!(nix::unistd::read(&read, &mut [0; 1]).unwrap(), 0);
        drop(read);
        recover(&worker);
    }
}

fn recover(worker: &Path) {
    let mut report = ExecutionReport::default();
    assert_eq!(
        ekdys_executor::execute(
            WorkerCommand::new(worker),
            "globalThis.handle = x => x;",
            "23",
            Duration::from_secs(1),
            &Cancellation::default(),
            &mut report
        )
        .unwrap(),
        "23"
    );
    assert!(report.worker.is_some() && report.cleanup_finished_us.is_some());
}
