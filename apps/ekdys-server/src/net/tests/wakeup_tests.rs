use super::*;
use crate::queue::{QueueMetrics, Receiver, Sender, bounded_notified};
use std::{
    net::TcpListener,
    sync::mpsc::{self, TryRecvError},
    thread,
};
use zeroize::Zeroizing;

fn connection() -> (
    Socket,
    TcpStream,
    Sender<Zeroizing<String>>,
    Receiver<Zeroizing<String>>,
) {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (tcp, _) = listener.accept().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let (outbound, inbox, wakeup) =
        bounded_notified(8, QueueMetrics::default(), deadline, || false).unwrap();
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
            // Deliberately distinguish a ready queue from the old timeout path
            // without relying on a scheduler meeting the production 25ms poll.
            poll: Duration::from_secs(2),
            shutdown: Arc::new(AtomicBool::new(false)),
            close: Some(Arc::new(AtomicBool::new(false))),
            wakeup: Some(wakeup),
        },
        peer,
        outbound,
        inbox,
    )
}

#[test]
fn outbound_wakes_a_network_reader_then_tcp_close_and_new_connection_recover() {
    let (mut socket, mut peer, outbound, inbox) = connection();
    peer.write_all(b"before").unwrap();
    let mut before = [0_u8; 6];
    let first_read = socket.read(&mut before);

    let (reading, started) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        let start = Instant::now();
        reading.send(()).unwrap();
        let result = socket.read(&mut [0_u8; 8]);
        (socket, result, start.elapsed())
    });
    started.recv_timeout(Duration::from_secs(1)).unwrap();
    let sent = outbound.try_send(Zeroizing::new("response".into()));
    let (mut socket, awakened, elapsed) = reader.join().unwrap();
    let response = inbox.try_recv();

    peer.write_all(b"after").unwrap();
    let mut after = [0_u8; 5];
    let next_read = socket.read(&mut after);
    let final_sent = outbound.try_send(Zeroizing::new("final response".into()));
    drop(outbound);
    let sender_closed = socket.read(&mut [0_u8; 1]);
    let final_response = inbox.try_recv();
    let disconnected = inbox.try_recv();

    // Ready TCP and notification EOF cannot override a revoked connection.
    peer.write_all(b"late").unwrap();
    socket
        .close
        .as_ref()
        .unwrap()
        .store(true, Ordering::Release);
    let revoked = socket.read(&mut [0_u8; 4]);
    socket
        .close
        .as_ref()
        .unwrap()
        .store(false, Ordering::Release);
    socket.deadline = Instant::now();
    let expired = socket.read(&mut [0_u8; 4]);
    socket.shutdown.store(true, Ordering::Release);
    let stopped = socket.read(&mut [0_u8; 4]);
    drop((socket, peer, inbox));

    let (mut fresh, mut peer, outbound, inbox) = connection();
    peer.write_all(b"fresh").unwrap();
    let mut recovered = [0_u8; 5];
    let recovered_read = fresh.read(&mut recovered);
    drop((fresh, peer, outbound, inbox));

    assert_eq!(first_read.unwrap(), 6);
    assert_eq!(&before, b"before");
    assert!(sent.is_ok());
    assert_eq!(awakened.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert!(
        elapsed < Duration::from_secs(1),
        "outbound waited for the TCP timeout: {elapsed:?}"
    );
    assert_eq!(response.as_deref().map(String::as_str), Ok("response"));
    assert_eq!(next_read.unwrap(), 5);
    assert_eq!(&after, b"after");
    assert!(final_sent.is_ok());
    assert_eq!(sender_closed.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(
        final_response.as_deref().map(String::as_str),
        Ok("final response")
    );
    assert_eq!(disconnected, Err(TryRecvError::Disconnected));
    assert_eq!(
        revoked.unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
    assert_eq!(expired.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(
        stopped.unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
    assert_eq!(recovered_read.unwrap(), 5);
    assert_eq!(&recovered, b"fresh");
}
