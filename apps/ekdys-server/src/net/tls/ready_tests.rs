use super::*;
use crate::queue::QueueMetrics;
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
    // A long poll exposes a second blocking read after stale readiness.
    let mut socket = Socket::new(
        tcp,
        deadline,
        Duration::from_secs(5),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    socket.control.close = Some(Arc::new(AtomicBool::new(false)));
    let (output, inbox) = socket.outbound_queue(8, QueueMetrics::default()).unwrap();
    peer.write_all(b"a").unwrap();
    socket.transport.wait_readable(&socket.control).unwrap();
    // Make a real readiness result stale before the read, deterministically.
    // Production has a sole reader, but kernels may report stale readiness.
    let mut byte = [0];
    drain.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"a");
    let (finished, completion) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        let result = socket
            .transport
            .read_available(&socket.control, &mut [0; 1]);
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
        fcntl(&socket.transport.tcp, FcntlArg::F_GETFL).unwrap(),
        original_flags
    );
    assert_eq!(
        socket.transport.tcp.read_timeout().unwrap(),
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
        .control
        .close
        .as_ref()
        .unwrap()
        .store(true, Ordering::Release);
    peer.write_all(b"late").unwrap();
    assert_eq!(
        socket
            .transport
            .read_available(&socket.control, &mut byte)
            .unwrap_err()
            .kind(),
        io::ErrorKind::ConnectionAborted
    );
    socket
        .control
        .close
        .as_ref()
        .unwrap()
        .store(false, Ordering::Release);
    socket.control.deadline = Instant::now();
    assert_eq!(
        socket
            .transport
            .read_available(&socket.control, &mut byte)
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
}
