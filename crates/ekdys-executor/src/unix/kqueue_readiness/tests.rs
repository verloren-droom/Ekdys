use super::*;
use std::{
    io::{Read, Write},
    net::Shutdown,
    process::{ChildStdin, Command, Stdio},
    thread,
    time::Instant,
};

struct OwnedChild(Child, Option<ChildStdin>);
impl OwnedChild {
    fn new() -> Self {
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        Self(child.into(), input)
    }
    fn finish(&mut self) -> super::super::child::Status {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "owned child did not exit");
            thread::sleep(Duration::from_millis(1));
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn channel() -> (UnixStream, UnixStream) {
    let (socket, peer) = UnixStream::pair().unwrap();
    socket.set_nonblocking(true).unwrap();
    (socket, peer)
}

#[test]
fn fractional_budget_observes_pending_response_and_eof_without_consuming_either() {
    let mut child = OwnedChild::new();
    let (socket, mut peer) = channel();
    let mut readiness = Readiness::new(&mut child.0).unwrap();
    assert_eq!(
        fcntl(&readiness.queue, FcntlArg::F_GETFD).unwrap() & FdFlag::FD_CLOEXEC.bits(),
        FdFlag::FD_CLOEXEC.bits()
    );
    assert!(
        !readiness
            .wait(Some(&socket), false, true, Duration::ZERO)
            .unwrap()
    );
    peer.write_all(b"pending").unwrap();
    // The result is OS readiness, independent of scheduler timing assertions.
    assert!(
        readiness
            .wait(Some(&socket), false, true, Duration::from_nanos(1))
            .unwrap()
    );
    let mut bytes = [0; 7];
    (&socket).read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"pending");
    assert!(
        !readiness
            .wait(Some(&socket), false, true, Duration::ZERO)
            .unwrap()
    );
    peer.shutdown(Shutdown::Write).unwrap();
    assert!(
        readiness
            .wait(Some(&socket), false, true, Duration::from_nanos(1))
            .unwrap()
    );
    assert_eq!((&socket).read(&mut bytes).unwrap(), 0);
    // Closing the socket must retire its permanently ready EOF filter.
    drop(socket);
    assert!(!readiness.wait(None, false, false, Duration::ZERO).unwrap());
    assert!(child.0.try_wait().unwrap().is_none());
    drop(child.1.take());
    assert!(
        readiness
            .wait(None, false, false, Duration::from_secs(1))
            .unwrap()
    );
    assert!(child.finish().success());
}

#[test]
fn write_interest_only_wakes_pending_requests_and_exit_cannot_substitute_for_eof() {
    for signal in [false, true] {
        let mut child = OwnedChild::new();
        let (socket, mut peer) = channel();
        let mut readiness = Readiness::new(&mut child.0).unwrap();
        assert!(
            readiness
                .wait(Some(&socket), true, false, Duration::from_nanos(1))
                .unwrap()
        );
        assert!(
            !readiness
                .wait(Some(&socket), false, true, Duration::ZERO)
                .unwrap()
        );
        if signal {
            child.0.kill().unwrap();
        }
        drop(child.1.take());
        assert!(
            readiness
                .wait(Some(&socket), false, true, Duration::from_secs(1))
                .unwrap()
        );
        assert_eq!(child.finish().success(), !signal);
        assert!(
            !readiness
                .wait(Some(&socket), false, true, Duration::ZERO)
                .unwrap()
        );
        // Exit notification is one-shot and did not consume socket data/EOF.
        peer.write_all(b"after exit").unwrap();
        peer.shutdown(Shutdown::Write).unwrap();
        assert!(
            readiness
                .wait(Some(&socket), false, true, Duration::from_nanos(1))
                .unwrap()
        );
        drop(readiness);
        let mut response = Vec::new();
        (&socket).read_to_end(&mut response).unwrap();
        assert_eq!(response, b"after exit");
        let mut reaped = Readiness::new(&mut child.0).unwrap();
        assert!(!reaped.process_registered);
        assert!(
            !reaped
                .wait(Some(&socket), false, false, Duration::ZERO)
                .unwrap()
        );
    }
}

#[test]
fn uncertain_process_registration_discards_it_but_socket_readiness_and_real_status_recover() {
    for error in [Errno::EINTR, Errno::ESRCH] {
        for installed in [false, true] {
            let mut child = OwnedChild::new();
            let (socket, mut peer) = channel();
            let pid = child.0.id();
            let mut registrations = 0;
            let mut readiness = Readiness::new_with_registration(&mut child.0, |queue, event| {
                registrations += 1;
                if installed {
                    queue.kevent(
                        &[event],
                        &mut [],
                        Some(*TimeSpec::from(Duration::ZERO).as_ref()),
                    )?;
                }
                Err(error)
            })
            .unwrap();
            assert_eq!(registrations, 1);
            assert!(!readiness.process_registered);
            assert_eq!(readiness.pid, pid as usize);
            peer.write_all(b"legal").unwrap();
            assert!(
                readiness
                    .wait(Some(&socket), false, true, Duration::from_nanos(1))
                    .unwrap()
            );
            let mut bytes = [0; 5];
            (&socket).read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, b"legal");
            drop(child.1.take());
            assert!(child.finish().success());
            assert!(
                !readiness
                    .wait(Some(&socket), false, false, Duration::ZERO)
                    .unwrap()
            );
            peer.shutdown(Shutdown::Write).unwrap();
            assert!(
                readiness
                    .wait(Some(&socket), false, true, Duration::ZERO)
                    .unwrap()
            );
            assert_eq!((&socket).read(&mut bytes).unwrap(), 0);
        }
    }
}

const RESOURCE_CHILD: &str = "unix::kqueue_readiness::tests::resource_failure_child";
fn resource_arguments() -> [&'static str; 4] {
    ["--exact", RESOURCE_CHILD, "--ignored", "--test-threads=1"]
}
#[test]
fn unavailable_event_descriptor_is_a_visible_transport_failure_in_isolation() {
    let result = Command::new(std::env::current_exe().unwrap())
        .args(resource_arguments())
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .unwrap();
    assert!(result.success());
}
#[test]
#[ignore = "isolated descriptor limit fixture; invoked only by its exact owner"]
fn resource_failure_child() {
    use nix::sys::resource::{Resource, getrlimit, setrlimit};
    assert_eq!(
        std::env::args().skip(1).collect::<Vec<_>>(),
        resource_arguments()
    );
    let mut child = OwnedChild::new();
    let original = getrlimit(Resource::RLIMIT_NOFILE).unwrap();
    setrlimit(Resource::RLIMIT_NOFILE, 0, original.1).unwrap();
    let result = Readiness::new(&mut child.0);
    setrlimit(Resource::RLIMIT_NOFILE, original.0, original.1).unwrap();
    drop(child);
    assert!(matches!(result, Err(ExecutorError::Transport)));
}

#[test]
fn interrupted_interest_changes_cannot_leave_eof_or_writability_enabled() {
    for installed in [false, true] {
        let mut child = OwnedChild::new();
        let (socket, peer) = channel();
        let mut readiness = Readiness::new(&mut child.0).unwrap();
        assert!(
            !readiness
                .wait_with(
                    Some(&socket),
                    true,
                    true,
                    Duration::ZERO,
                    |queue, changes, _, _| {
                        if installed {
                            queue.kevent(
                                changes,
                                &mut [],
                                Some(*TimeSpec::from(Duration::ZERO).as_ref()),
                            )?;
                        }
                        Err(Errno::EINTR)
                    }
                )
                .unwrap()
        );
        // The exchange can observe EOF/finish a write before its next wait.
        peer.shutdown(Shutdown::Write).unwrap();
        assert!(
            !readiness
                .wait(Some(&socket), false, false, Duration::ZERO)
                .unwrap()
        );
        assert!(
            !readiness
                .wait(Some(&socket), false, false, Duration::ZERO)
                .unwrap()
        );
        assert!(
            readiness
                .wait(Some(&socket), false, true, Duration::from_nanos(1))
                .unwrap()
        );
        drop(readiness);
        drop(child.1.take());
        assert!(child.finish().success());
    }
}
