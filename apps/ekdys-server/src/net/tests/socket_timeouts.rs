//! Native timeout reuse must preserve changing budgets and connection lifetime.

use super::*;
use crate::net::tls::POLL;

fn connection() -> (Socket, TcpStream) {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    peer.set_read_timeout(Some(WRITE_TIME)).unwrap();
    peer.set_write_timeout(Some(WRITE_TIME)).unwrap();
    let (tcp, _) = listener.accept().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    (
        Socket {
            tcp,
            #[cfg(any(not(unix), target_os = "aix"))]
            applied_read_timeout: None,
            #[cfg(any(not(unix), target_vendor = "apple", target_os = "aix"))]
            applied_write_timeout: None,
            timeout_updates: (0, 0),
            #[cfg(test)]
            write_blocked: None,
            deadline,
            write_deadline: deadline,
            poll: POLL,
            shutdown: Arc::new(AtomicBool::new(false)),
            close: Some(Arc::new(AtomicBool::new(false))),
            #[cfg(unix)]
            wakeup: None,
        },
        peer,
    )
}

fn exchange(socket: &mut Socket, peer: &mut TcpStream, value: u8) {
    peer.write_all(&[value]).unwrap();
    let mut received = [0];
    socket.read_exact(&mut received).unwrap();
    assert_eq!(received, [value]);
    socket.write_all(&received).unwrap();
    peer.read_exact(&mut received).unwrap();
    assert_eq!(received, [value]);
}

#[test]
fn repeated_native_io_reuses_options_but_shorter_budgets_and_closed_owners_still_win() {
    let updates = if cfg!(all(unix, not(target_os = "aix"))) {
        0
    } else {
        1
    };
    let write_updates = if cfg!(all(
        unix,
        not(any(target_vendor = "apple", target_os = "aix"))
    )) {
        0
    } else {
        1
    };
    for revoke in [true, false] {
        let (mut socket, mut peer) = connection();
        for value in 0..16 {
            exchange(&mut socket, &mut peer, value);
        }
        assert_eq!(socket.timeout_updates, (updates, write_updates));
        // Kernels may round an option to their native timer resolution. Check
        // the applied native values without assuming identical OS precision.
        let initial_read = socket.tcp.read_timeout().unwrap();
        let initial_write = socket.tcp.write_timeout().unwrap();
        assert_eq!(initial_read.is_some(), updates != 0);
        assert!(initial_read.is_none_or(|value| !value.is_zero() && value <= WRITE_TIME));
        assert_eq!(initial_write.is_some(), write_updates != 0);
        assert!(initial_write.is_none_or(|value| !value.is_zero() && value <= POLL));

        socket.poll = Duration::from_millis(5);
        exchange(&mut socket, &mut peer, 16);
        assert_eq!(socket.timeout_updates, (2 * updates, 2 * write_updates));
        let shortened_read = socket.tcp.read_timeout().unwrap();
        let shortened_write = socket.tcp.write_timeout().unwrap();
        assert_eq!(shortened_read.is_some(), updates != 0);
        assert!(shortened_read.is_none_or(|value| !value.is_zero() && Some(value) <= initial_read));
        assert_eq!(shortened_write.is_some(), write_updates != 0);
        assert!(
            shortened_write.is_none_or(|value| !value.is_zero() && Some(value) <= initial_write)
        );

        // Leave seconds of scheduler headroom while proving that the original
        // absolute deadlines cap both directions independently of the poll.
        socket.poll = Duration::from_secs(10);
        socket.deadline = Instant::now() + Duration::from_secs(5);
        socket.write_deadline = Instant::now() + Duration::from_secs(4);
        exchange(&mut socket, &mut peer, 17);
        assert_eq!(socket.timeout_updates, (3 * updates, 3 * write_updates));
        let read_timeout = socket.tcp.read_timeout().unwrap();
        let write_timeout = socket.tcp.write_timeout().unwrap();
        assert_eq!(read_timeout.is_some(), updates != 0);
        assert!(
            read_timeout.is_none_or(|value| !value.is_zero() && value <= Duration::from_secs(5))
        );
        assert_eq!(write_timeout.is_some(), write_updates != 0);
        assert!(write_timeout.is_none_or(|value| !value.is_zero() && value <= POLL));

        // Bytes already readable must stay unread when the original owner is
        // closed or expires; a rejected write must not reach the peer.
        peer.write_all(b"late").unwrap();
        let expected = if revoke {
            socket
                .close
                .as_ref()
                .unwrap()
                .store(true, Ordering::Release);
            io::ErrorKind::ConnectionAborted
        } else {
            socket.deadline = Instant::now();
            io::ErrorKind::TimedOut
        };
        assert_eq!(socket.read(&mut [0; 4]).unwrap_err().kind(), expected);
        assert_eq!(socket.write(b"forbidden").unwrap_err().kind(), expected);
        assert_eq!(socket.timeout_updates, (3 * updates, 3 * write_updates));
        assert_eq!(socket.tcp.read_timeout().unwrap(), read_timeout);
        assert_eq!(socket.tcp.write_timeout().unwrap(), write_timeout);
        let mut pending = [0; 4];
        socket.tcp.read_exact(&mut pending).unwrap();
        assert_eq!(&pending, b"late");
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut [0; 1]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop((socket, peer));

        let (mut fresh, mut peer) = connection();
        exchange(&mut fresh, &mut peer, 18);
        assert_eq!(fresh.timeout_updates, (updates, write_updates));
        assert_eq!(fresh.tcp.read_timeout().unwrap(), initial_read);
        assert_eq!(fresh.tcp.write_timeout().unwrap(), initial_write);
    }
}
