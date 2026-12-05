use super::*;
use ekdys_executor::with_descriptor_setup;
use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use nix::sys::socket::{AddressFamily, SockFlag, SockType, SockaddrIn, socket};
#[cfg(target_os = "linux")]
use std::net::TcpStream;
use std::{
    io::{Read, Write},
    net::SocketAddrV4,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    os::fd::AsRawFd,
    time::Duration,
    time::Instant,
};
#[cfg(target_vendor = "apple")]
mod apple {
    use nix::{getsockopt_impl, libc, setsockopt_impl, sockopt_impl};
    sockopt_impl!(NoSigPipe, Both, libc::SOL_SOCKET, libc::SO_NOSIGPIPE, bool);
}

/// Fill only a synthetic loopback accept queue. Prove it blocks before using
/// it: backlog sizes and completed-handshake queue rules differ across OSes.
#[cfg(target_os = "linux")]
pub(crate) fn pending_listener() -> (TcpListener, Vec<TcpStream>, SocketAddrV4) {
    use nix::sys::socket::{Backlog, listen};
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listen(&listener, Backlog::new(1).unwrap()).unwrap();
    let SocketAddr::V4(address) = listener.local_addr().unwrap() else {
        panic!("IPv4 fixture required")
    };
    let mut pending = Vec::new();
    for _ in 0..16 {
        let started = Instant::now();
        match TcpStream::connect_timeout(&address.into(), Duration::from_millis(80)) {
            Ok(stream) => pending.push(stream),
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                assert!(started.elapsed() >= Duration::from_millis(60));
                eprintln!("blocked loopback queue after {} connections", pending.len());
                return (listener, pending, address);
            }
            Err(error) => panic!("unexpected fixture failure: {error}"),
        }
    }
    panic!("fixture did not establish a blocked connect")
}

#[test]
#[cfg(target_os = "linux")]
fn pending_connect_observes_original_cancel_and_deadline_then_recovers() {
    let (_listener, _pending, address) = pending_listener();
    let started = Instant::now();
    let cancelled = || started.elapsed() >= Duration::from_millis(40);
    // Use the real peer Control, aged to the final second of its unchanged
    // 15-second lifetime, so the old blocking call fails in a finite time.
    let control = crate::peers::Control::new(started - Duration::from_secs(14), &cancelled);
    let result = connect(
        address,
        started + Duration::from_secs(1),
        &|| control.check(),
        "peer_connect_failed",
    );
    assert_eq!(result.err(), Some("peer_cancelled"));
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "cancel waited {:?}",
        started.elapsed()
    );

    let deadline = Instant::now() + Duration::from_millis(80);
    assert_eq!(
        connect(
            address,
            deadline,
            &|| {
                if Instant::now() >= deadline {
                    Err("package_deadline_exceeded")
                } else {
                    Ok(())
                }
            },
            "package_connect_failed"
        )
        .err(),
        Some("package_deadline_exceeded")
    );
    assert!(Instant::now().duration_since(deadline) < Duration::from_millis(400));
    // Only this test owns the selected ephemeral endpoint. A canceled client
    // must not leave a SYN_SENT socket alive until the kernel's TCP timeout.
    let remote = format!("0100007F:{:04X}", address.port());
    let sockets = std::fs::read_to_string("/proc/net/tcp").unwrap();
    assert!(!sockets.lines().any(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        fields.get(2) == Some(&remote.as_str()) && fields.get(3) == Some(&"02")
    }));
    eprintln!("pending cancellation observed; expired socket released before recovery");
    connected_and_refused_then_recovers();
}

#[test]
fn connected_and_refused_then_recovers() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let SocketAddr::V4(address) = listener.local_addr().unwrap() else {
        unreachable!()
    };
    assert_eq!(
        connect(
            address,
            Instant::now() + Duration::from_secs(1),
            &|| Err("package_cancelled"),
            "package_connect_failed"
        )
        .err(),
        Some("package_cancelled")
    );
    let mut stream = connect(
        address,
        Instant::now() + Duration::from_secs(1),
        &|| Ok(()),
        "package_connect_failed",
    )
    .unwrap();
    assert!(
        FdFlag::from_bits_truncate(fcntl(&stream, FcntlArg::F_GETFD).unwrap())
            .contains(FdFlag::FD_CLOEXEC)
    );
    assert!(
        !OFlag::from_bits_truncate(fcntl(&stream, FcntlArg::F_GETFL).unwrap())
            .contains(OFlag::O_NONBLOCK)
    );
    #[cfg(target_vendor = "apple")]
    assert!(nix::sys::socket::getsockopt(&stream, apple::NoSigPipe).unwrap());
    let (mut accepted, _) = listener.accept().unwrap();
    stream.write_all(b"synthetic").unwrap();
    let mut bytes = [0; 9];
    accepted.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"synthetic");
    drop(accepted);
    drop(stream);
    drop(listener);
    // Reserve a non-listening endpoint. A dropped listener's old port can be
    // assigned to another parallel journey, which would make connect succeed.
    let refused = with_descriptor_setup(None, &|| Ok(()), "fixture_socket_failed", || {
        let fd = socket(
            AddressFamily::Inet,
            SockType::Stream,
            SockFlag::empty(),
            None,
        )
        .unwrap();
        fcntl(&fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).unwrap();
        nix::sys::socket::bind(fd.as_raw_fd(), &SockaddrIn::new(127, 0, 0, 1, 0)).unwrap();
        Ok(fd)
    })
    .unwrap();
    let address: SockaddrIn = nix::sys::socket::getsockname(refused.as_raw_fd()).unwrap();
    assert_eq!(
        connect(
            SocketAddrV4::new(address.ip(), address.port()),
            Instant::now() + Duration::from_secs(1),
            &|| Ok(()),
            "package_connect_failed"
        )
        .err(),
        Some("package_connect_failed")
    );
    drop(refused);
}

#[test]
fn launch_gate_wait_is_cancellable_before_socket_creation() {
    use std::{sync::mpsc, thread};
    let (entered, ready) = mpsc::channel();
    let (release, stopped) = mpsc::channel();
    thread::scope(|scope| {
        let owner = scope.spawn(move || {
            ekdys_executor::with_launch(
                None,
                || Ok(()),
                "fixture_gate_failed",
                || {
                    entered.send(()).unwrap();
                    stopped.recv_timeout(Duration::from_secs(2)).unwrap();
                    Ok(())
                },
            )
            .unwrap();
        });
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        let started = Instant::now();
        let result = connect(
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1),
            started + Duration::from_secs(1),
            &|| {
                if started.elapsed() >= Duration::from_millis(40) {
                    Err("package_cancelled")
                } else {
                    Ok(())
                }
            },
            "package_connect_failed",
        );
        release.send(()).unwrap();
        owner.join().unwrap();
        assert_eq!(result.err(), Some("package_cancelled"));
        assert!(started.elapsed() < Duration::from_millis(500));
    });
}
