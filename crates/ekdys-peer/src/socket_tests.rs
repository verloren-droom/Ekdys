//! Real loopback backpressure, cancellation and original absolute deadlines.
use super::*;
use nix::sys::socket::{setsockopt, sockopt};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

#[test]
fn live_idle_read_stops_at_supervisor_close() {
    use nix::sys::socket::{MsgFlags, recv};
    use std::os::{fd::AsRawFd, unix::net::UnixStream};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (connection, _) = listener.accept().unwrap();
    let (supervisor, monitored) = UnixStream::pair().unwrap();
    let (waiting, ready) = mpsc::sync_channel(1);
    std::thread::scope(|scope| {
        let owner = scope.spawn(|| {
            let lifetime = crate::account::live::Lifetime::new(Instant::now());
            lifetime.wait();
            let cancel = || {
                !matches!(
                    recv(
                        monitored.as_raw_fd(),
                        &mut [0; 1],
                        MsgFlags::MSG_PEEK | MsgFlags::MSG_DONTWAIT
                    ),
                    Err(Errno::EAGAIN)
                )
            };
            let control = Control::for_live(&lifetime, &cancel).with_idle_wakeup(monitored.as_fd());
            let mut socket = Socket::new(connection, &control).unwrap();
            waiting.send(()).unwrap();
            assert_eq!(
                socket.read(&mut [0; 1]).unwrap_err().to_string(),
                "peer_cancelled"
            );
            socket.close().unwrap();
        });
        ready.recv_timeout(Duration::from_secs(1)).unwrap();
        drop(supervisor);
        let start = Instant::now();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        assert_eq!((&peer).read(&mut [0; 1]).unwrap(), 0);
        owner.join().unwrap();
        assert!(start.elapsed() < Duration::from_millis(750));
    });
}

#[test]
fn blocked_writes_cancel_or_expire_without_waiting_for_a_reader_then_recover() {
    for expire in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut receiver, _) = listener.accept().unwrap();
        setsockopt(&client, sockopt::SndBuf, &4096).unwrap();
        setsockopt(&receiver, sockopt::RcvBuf, &4096).unwrap();
        let stopped = AtomicBool::new(false);
        let (blocked, observed) = mpsc::sync_channel(1);
        std::thread::scope(|scope| {
            let task = scope.spawn(|| {
                let cancel = || stopped.load(Ordering::Acquire);
                let started = Instant::now()
                    - if expire {
                        Duration::from_millis(14700)
                    } else {
                        Duration::ZERO
                    };
                let control = Control::new(started, &cancel);
                let mut socket = Socket::new(client, &control).unwrap();
                assert!(socket.socket.nodelay().unwrap());
                let bytes = [0x5a; 4096];
                let mut signalled = false;
                let mut sent = 0;
                let error = loop {
                    let result = socket.transfer(true, |tcp| {
                        let result = tcp.write(&bytes);
                        if result
                            .as_ref()
                            .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock)
                            && !signalled
                        {
                            signalled = true;
                            blocked.send(()).unwrap();
                        }
                        result
                    });
                    match result {
                        Ok(0) => panic!("unexpected write zero"),
                        Ok(count) => {
                            sent += count;
                            assert!(sent < 8 * 1024 * 1024, "receiver unexpectedly unbounded");
                        }
                        Err(error) => break error,
                    }
                };
                assert!(signalled && sent > 0);
                assert_eq!(
                    error.to_string(),
                    if expire {
                        "peer_deadline_exceeded"
                    } else {
                        "peer_cancelled"
                    }
                );
                socket.close().unwrap();
            });
            observed.recv_timeout(Duration::from_secs(2)).unwrap();
            let started = Instant::now();
            if !expire {
                stopped.store(true, Ordering::Release);
            }
            task.join().unwrap();
            assert!(started.elapsed() < Duration::from_millis(750));
        });
        receiver
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut bytes = Vec::new();
        receiver.read_to_end(&mut bytes).unwrap();
        assert!(!bytes.is_empty() && bytes.len() < 8 * 1024 * 1024);
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let mut socket = Socket::new(client, &control).unwrap();
    socket.write_all(b"fresh").unwrap();
    let mut body = [0; 5];
    peer.read_exact(&mut body).unwrap();
    assert_eq!(&body, b"fresh");
    peer.shutdown(Shutdown::Both).unwrap();
    assert_eq!(socket.read(&mut [0; 1]).unwrap(), 0);
    socket.close().unwrap();
}
