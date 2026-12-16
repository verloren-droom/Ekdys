use super::*;
use crate::net::tls::{HANDSHAKE_TIME, POLL};
use std::sync::mpsc::{self, RecvTimeoutError};

fn connection() -> (Socket, TcpStream) {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (tcp, _) = listener.accept().unwrap();
    let deadline = Instant::now() + HANDSHAKE_TIME;
    let socket = Socket::new(
        tcp,
        deadline,
        HANDSHAKE_TIME,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    (socket, peer)
}

// Saturate real TCP before starting the operation; a small send buffer alone
// does not prevent the peer's receive window from accepting the next write.
#[cfg(all(unix, not(target_os = "aix")))]
fn blocked_connection() -> (Socket, TcpStream, usize) {
    use nix::sys::socket::{setsockopt, sockopt};
    let (mut socket, peer) = connection();
    setsockopt(&socket.transport().tcp, sockopt::SndBuf, &4096).unwrap();
    setsockopt(&peer, sockopt::RcvBuf, &65536).unwrap();
    peer.set_read_timeout(Some(WRITE_TIME)).unwrap();
    socket.transport().tcp.set_nonblocking(true).unwrap();
    let mut filled = 0;
    for _ in 0..4 {
        loop {
            match socket.transport().tcp.write(&[0; 4096]) {
                Ok(0) => panic!("TCP closed while preparing backpressure"),
                Ok(count) => {
                    filled += count;
                    assert!(filled <= 2 * 1024 * 1024, "TCP did not reach backpressure");
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("TCP saturation failed: {error}"),
            }
        }
        thread::sleep(POLL);
    }
    socket.transport().tcp.set_nonblocking(false).unwrap();
    (socket, peer, filled)
}

#[cfg(all(unix, not(target_os = "aix")))]
#[test]
fn blocked_write_survives_short_backpressure_without_replaying_bytes_or_changing_mode() {
    use nix::fcntl::{FcntlArg, fcntl};
    let (mut socket, mut peer, filled) = blocked_connection();
    let flags = fcntl(&socket.transport().tcp, FcntlArg::F_GETFL).unwrap();
    let timeout = socket.transport().tcp.write_timeout().unwrap();
    socket.control.poll = POLL;
    let (outbound, inbox) = socket.outbound_queue(8, QueueMetrics::default()).unwrap();
    let (blocked, first_retry) = mpsc::sync_channel(1);
    socket.transport().write_blocked = Some(blocked);
    let (finished, result) = mpsc::sync_channel(1);
    let mut marker = vec![0; 1_048_576];
    let writer = thread::spawn(move || {
        let bytes = vec![b'f'; 1_048_576];
        let now = Instant::now();
        socket.control.deadline = now + HANDSHAKE_TIME;
        socket.control.write_deadline = now + WRITE_TIME;
        let written = socket.write_all(&bytes).map_err(|error| error.kind());
        let _ = finished.send(written);
        socket
    });
    // Release the peer after the actual socket retry instead of consuming part
    // of the write budget waiting on a second timer on the reader's thread.
    let retry = first_retry.recv_timeout(WRITE_TIME);
    let pending = result.try_recv();
    outbound
        .try_send(zeroize::Zeroizing::new("queued".into()))
        .unwrap();
    let drained = io::copy(&mut (&mut peer).take(filled as u64), &mut io::sink());
    let received = peer.read_exact(&mut marker);
    let completed = result.recv_timeout(WRITE_TIME);
    if completed.is_err() {
        let _ = peer.shutdown(Shutdown::Both);
    }
    let joined = writer.join();

    retry.expect("saturated TCP should make the writer retry");
    assert!(
        matches!(pending, Err(mpsc::TryRecvError::Empty)),
        "short poll abandoned the write: {pending:?}"
    );
    assert_eq!(drained.unwrap(), filled as u64);
    received.unwrap();
    assert!(marker.iter().all(|byte| *byte == b'f'));
    assert_eq!(completed.unwrap(), Ok(()));
    let mut socket = joined.unwrap();
    // The write wait must leave the queue signal for the reader, even when
    // fresh TCP data also becomes readable before the next turn.
    peer.write_all(b"x").unwrap();
    let mut byte = [0];
    assert_eq!(
        socket.read(&mut byte).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(inbox.try_recv().unwrap().as_str(), "queued");
    socket.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"x");
    assert_eq!(
        fcntl(&socket.transport().tcp, FcntlArg::F_GETFL).unwrap(),
        flags
    );
    let applied = socket.transport().tcp.write_timeout().unwrap();
    if cfg!(target_vendor = "apple") {
        assert!(applied.is_some_and(|value| !value.is_zero() && value <= POLL));
    } else {
        assert_eq!(applied, timeout);
    }
    peer.set_nonblocking(true).unwrap();
    assert_eq!(
        peer.read(&mut [0; 1]).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[cfg(all(unix, not(target_os = "aix")))]
#[test]
fn blocked_write_observes_shutdown_revocation_and_original_deadline_then_recovers() {
    for terminal in 0..3 {
        let (mut socket, peer, _) = blocked_connection();
        let shutdown = socket.control.shutdown.clone();
        let close = Arc::new(AtomicBool::new(false));
        socket.control.close = Some(close.clone());
        socket.control.poll = POLL;
        let (started, operation) = mpsc::sync_channel(0);
        let (finished, result) = mpsc::sync_channel(1);
        let writer = thread::spawn(move || {
            let bytes = vec![b'f'; 1_048_576];
            let now = Instant::now();
            socket.control.deadline = now + HANDSHAKE_TIME;
            socket.control.write_deadline = if terminal == 2 {
                now + WRITE_TIME
            } else {
                socket.control.deadline
            };
            started.send(socket.control.write_deadline).unwrap();
            let result = socket.write_all(&bytes).map_err(|error| error.kind());
            let _ = finished.send((result, Instant::now()));
        });
        let deadline = operation.recv_timeout(WRITE_TIME).unwrap();
        let pending = if terminal == 2 {
            result.recv_timeout(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(POLL * 4),
            )
        } else {
            result.recv_timeout(POLL * 4)
        };
        if terminal == 0 {
            shutdown.store(true, Ordering::Release);
        } else if terminal == 1 {
            close.store(true, Ordering::Release);
        }
        let completed = if matches!(pending, Err(RecvTimeoutError::Timeout)) {
            result.recv_timeout(WRITE_TIME)
        } else {
            pending
        };
        if completed.is_err() {
            let _ = peer.shutdown(Shutdown::Both);
        }
        let joined = writer.join();
        drop(peer);
        let (outcome, finished_at) = completed.unwrap_or_else(|error| {
            panic!("terminal {terminal}: blocked write ignored owner state or deadline: {error:?}")
        });
        if terminal != 2 {
            assert!(
                matches!(pending, Err(RecvTimeoutError::Timeout)),
                "write returned before owner change: {pending:?}"
            );
        } else {
            assert!(
                finished_at >= deadline,
                "write returned before original deadline"
            );
        }
        assert!(joined.is_ok());
        assert_eq!(
            outcome,
            Err(if terminal == 2 {
                io::ErrorKind::TimedOut
            } else {
                io::ErrorKind::ConnectionAborted
            })
        );
    }
    let (mut fresh, mut peer) = connection();
    fresh.write_all(b"fresh").unwrap();
    peer.set_read_timeout(Some(WRITE_TIME)).unwrap();
    let mut marker = [0; 5];
    peer.read_exact(&mut marker).unwrap();
    assert_eq!(&marker, b"fresh");
}

#[test]
fn backpressure_does_not_block_session_revocation_or_network_shutdown() {
    for revoke in [true, false] {
        let mut fixture = Fixture::new();
        let cookie = fixture.login();
        let mut ws = fixture.websocket(&cookie);
        for _ in 0..32 {
            ws.send(Message::Text("synthetic-pending-input".into()))
                .unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while fixture.shared.metrics.snapshot().input_backpressure == 0 {
            assert!(
                Instant::now() < deadline,
                "reader did not enter backpressure"
            );
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(fixture.actor_metrics.snapshot().depth, 32);
        let stopped = Instant::now();
        if revoke {
            SessionControl::new(fixture.shared.sessions.clone())
                .revoke("subject:1")
                .unwrap();
        } else {
            fixture.shutdown.store(true, Ordering::Release);
        }
        while fixture.shared.sessions.lock().unwrap().slots[0]
            .active
            .is_some()
        {
            assert!(
                stopped.elapsed() < WRITE_TIME,
                "backpressure prevented lifecycle cleanup"
            );
            thread::sleep(Duration::from_millis(1));
        }
        drop(ws);
        // The actor is deliberately absent. Lifecycle try_send retains its
        // original full outcome; draining releases all accepted test payloads.
        let queued: Vec<_> = fixture.commands.try_iter().collect();
        assert_eq!(queued.len(), 32);
        assert_eq!(fixture.shared.metrics.snapshot().input_queue_full, 0);
        drop(queued);
        if revoke {
            let cookie = fixture.login();
            let mut fresh = fixture.websocket(&cookie);
            let Command::Connect {
                outbound: _outbound,
                ..
            } = fixture
                .commands
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
            else {
                panic!("fresh session did not connect");
            };
            fresh
                .send(Message::Text("synthetic-fresh-input".into()))
                .unwrap();
            assert!(
                matches!(fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
                Command::Input { text, .. } if text.as_str() == "synthetic-fresh-input")
            );
        } else {
            assert_eq!(fixture.owner.take().unwrap().join().unwrap(), Ok(()));
            assert!(stopped.elapsed() < WRITE_TIME);
        }
    }
}

#[test]
fn shutdown_interrupts_an_unnotified_reader_and_fresh_delayed_input_still_succeeds() {
    let (mut socket, peer) = connection();
    let empty_started = Instant::now();
    let empty_read = socket.read(&mut []);
    let empty_elapsed = empty_started.elapsed();
    let shutdown = socket.control.shutdown.clone();
    let (reading, started) = mpsc::sync_channel(1);
    let (finished, result) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        let _ = reading.send(());
        let read = socket.read(&mut [0; 1]);
        let _ = finished.send(read);
    });
    let entered = started.recv_timeout(Duration::from_secs(1));
    // Observe an actual TCP reader staying pending across several normal poll
    // periods before changing the shared owner state. No TCP bytes are sent.
    let pending = result.recv_timeout(POLL * 4);
    let stopping = Instant::now();
    shutdown.store(true, Ordering::Release);
    let stopped = result.recv_timeout(WRITE_TIME);
    let stop_elapsed = stopping.elapsed();
    if stopped.is_err() {
        // An old blocking implementation must fail the timing check without
        // leaving its network thread alive or waiting for its three-second TTL.
        let _ = peer.shutdown(Shutdown::Both);
    }
    let joined = reader.join();
    drop(peer);

    assert_eq!(empty_read.unwrap(), 0);
    assert!(
        empty_elapsed < WRITE_TIME,
        "empty read waited: {empty_elapsed:?}"
    );
    assert!(entered.is_ok(), "TCP reader did not start");
    assert!(
        matches!(pending, Err(RecvTimeoutError::Timeout)),
        "TCP reader returned before shutdown: {pending:?}"
    );
    assert!(joined.is_ok(), "TCP reader panicked");
    let stopped = stopped.expect("shutdown did not interrupt the blocked TCP reader within 250ms");
    assert_eq!(
        stopped.unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
    assert!(
        stop_elapsed < WRITE_TIME,
        "shutdown waited: {stop_elapsed:?}"
    );

    // An idle poll timeout is internal waiting, not an early TLS read failure.
    // A separate legal connection can deliver bytes after several 25ms polls.
    let (mut socket, mut peer) = connection();
    let (reading, started) = mpsc::sync_channel(1);
    let (finished, result) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        let _ = reading.send(());
        let mut bytes = [0; 5];
        let read = socket.read(&mut bytes);
        let _ = finished.send((read, bytes));
    });
    let entered = started.recv_timeout(Duration::from_secs(1));
    let pending = result.recv_timeout(POLL * 4);
    let sent = peer.write_all(b"fresh");
    let completed = result.recv_timeout(WRITE_TIME);
    if completed.is_err() {
        let _ = peer.shutdown(Shutdown::Both);
    }
    let joined = reader.join();
    drop(peer);

    assert!(entered.is_ok(), "fresh TCP reader did not start");
    assert!(
        matches!(pending, Err(RecvTimeoutError::Timeout)),
        "idle TCP reader returned before legal input: {pending:?}"
    );
    assert!(sent.is_ok(), "fresh TCP input failed");
    assert!(joined.is_ok(), "fresh TCP reader panicked");
    let (read, bytes) = completed.expect("fresh TCP reader did not receive delayed input");
    assert_eq!(read.unwrap(), 5);
    assert_eq!(&bytes, b"fresh");
}
