use super::*;
use crate::queue::{QueueMetrics, bounded_notified};
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use std::{
    net::{Ipv4Addr, TcpListener},
    sync::mpsc,
    thread,
};

#[test]
fn stale_tcp_readiness_never_blocks_output_or_changes_the_shared_socket_mode() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let (tcp, _) = listener.accept().unwrap();
    let mut drain = tcp.try_clone().unwrap();
    drain
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let original_flags = fcntl(&tcp, FcntlArg::F_GETFL).unwrap();
    assert!(!OFlag::from_bits_retain(original_flags).contains(OFlag::O_NONBLOCK));
    let deadline = Instant::now() + Duration::from_secs(10);
    let (output, inbox, wakeup) =
        bounded_notified(8, QueueMetrics::default(), deadline, || false).unwrap();
    let mut socket = Socket {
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
        // A long bound exposes a second blocking read. The regression does not
        // require macOS/Linux to meet the performance suite's 25ms target.
        poll: Duration::from_secs(5),
        shutdown: Arc::new(AtomicBool::new(false)),
        close: Some(Arc::new(AtomicBool::new(false))),
        wakeup: Some(wakeup),
    };
    peer.write_all(b"a").unwrap();
    socket.wait_readable().unwrap();
    // Make a real readiness result stale before the read, deterministically.
    // Production has a sole reader, but kernels may report stale readiness.
    let mut byte = [0];
    drain.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"a");
    let (finished, completion) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        let result = socket.read_available(&mut [0; 1]);
        finished.send(result.map_err(|error| error.kind())).unwrap();
        socket
    });
    let completed = completion.recv_timeout(Duration::from_secs(1));
    // Rescue the old blocking implementation before joining. This byte must
    // stay unread when readiness causes a nonblocking WouldBlock return.
    peer.write_all(b"b").unwrap();
    let mut socket = reader.join().unwrap();
    let rescue = if completed.is_err() {
        completion.recv_timeout(Duration::from_secs(1)).ok()
    } else {
        None
    };
    assert_eq!(
        completed,
        Ok(Err(io::ErrorKind::WouldBlock)),
        "readiness led to a second wait: {rescue:?}"
    );
    assert_eq!(
        fcntl(&socket.tcp, FcntlArg::F_GETFL).unwrap(),
        original_flags
    );
    assert_eq!(
        socket.tcp.read_timeout().unwrap(),
        Some(Duration::from_secs(1))
    );

    output
        .try_send(zeroize::Zeroizing::new("synthetic reply".into()))
        .unwrap();
    let wake = socket.read(&mut byte).unwrap_err().kind();
    assert_eq!(wake, io::ErrorKind::WouldBlock);
    assert_eq!(inbox.try_recv().unwrap().as_str(), "synthetic reply");
    socket.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"b");
    socket.write_all(b"reply").unwrap();
    let mut reply = [0; 5];
    peer.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"reply");
    socket
        .close
        .as_ref()
        .unwrap()
        .store(true, Ordering::Release);
    peer.write_all(b"late").unwrap();
    assert_eq!(
        socket.read_available(&mut byte).unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
    socket
        .close
        .as_ref()
        .unwrap()
        .store(false, Ordering::Release);
    socket.deadline = Instant::now();
    assert_eq!(
        socket.read_available(&mut byte).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
}
