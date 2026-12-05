//! Authenticated wire journeys; count actual TLS records, not elapsed averages.
use super::*;
use std::{io, net::TcpStream, sync::atomic::AtomicUsize};

// Deliver exactly one TLS record at a time to rustls. TLS still verifies every
// byte; this fixture only counts record boundaries and never decodes ciphertext.
struct Records {
    socket: TcpStream,
    header: [u8; 5],
    header_bytes: usize,
    remaining: usize,
    count: Arc<AtomicUsize>,
}
impl Read for Records {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let header = self.header_bytes < 5;
        let limit = if header {
            5 - self.header_bytes
        } else {
            self.remaining
        };
        let length = out.len().min(limit);
        let n = self.socket.read(&mut out[..length])?;
        if header {
            self.header[self.header_bytes..self.header_bytes + n].copy_from_slice(&out[..n]);
            self.header_bytes += n;
            if self.header_bytes == 5 {
                self.remaining = u16::from_be_bytes([self.header[3], self.header[4]]) as usize;
                assert!(self.remaining > 0 && self.remaining <= 18432);
            }
        } else {
            self.remaining -= n;
            if self.remaining == 0 {
                if self.header[0] == 23 {
                    self.count.fetch_add(1, Ordering::Relaxed);
                }
                self.header_bytes = 0;
            }
        }
        Ok(n)
    }
}
impl Write for Records {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        self.socket.write(input)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

#[test]
fn header_and_body_share_one_authenticated_tls_record_and_large_frames_remain_bounded() {
    let pki = Pki::new();
    for length in [0, 7, 4096, 16380, 16384, MAX_PAYLOAD_BYTES] {
        let listener = TcpListener::bind(local(0)).unwrap();
        let address = match listener.local_addr().unwrap() {
            std::net::SocketAddr::V4(a) => a,
            _ => unreachable!(),
        };
        let config = pki.server_config(1);
        let body = vec![0xa7; length];
        let records = Arc::new(AtomicUsize::new(0));
        std::thread::scope(|scope| {
            let server = scope.spawn(|| {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                socket.set_nodelay(true).unwrap();
                let records = Records {
                    socket,
                    header: [0; 5],
                    header_bytes: 0,
                    remaining: 0,
                    count: records.clone(),
                };
                let mut stream = rustls::StreamOwned::new(
                    rustls::ServerConnection::new(config).unwrap(),
                    records,
                );
                let expected = preface();
                let mut received = vec![0; expected.len()];
                stream.read_exact(&mut received).unwrap();
                assert_eq!(received, expected);
                // The production client cannot send its frame before this reply.
                records_count_reset(&stream.sock);
                stream.write_all(&expected).unwrap();
                stream.flush().unwrap();
                let mut bytes = [0; 4];
                stream.read_exact(&mut bytes).unwrap();
                assert_eq!(u32::from_be_bytes(bytes) as usize, length);
                let mut received = vec![0; length];
                stream.read_exact(&mut received).unwrap();
                assert_eq!(received, body);
                let count = stream.sock.count.load(Ordering::Relaxed);
                if length <= 4096 {
                    assert_eq!(count, 1, "length {length}: fragmented TLS frame");
                } else {
                    assert!((1..=8).contains(&count), "length {length}: {count} records");
                }
                stream.write_all(&0u32.to_be_bytes()).unwrap();
                stream.conn.send_close_notify();
                stream.flush().unwrap();
                assert_eq!(stream.read(&mut [0; 1]).unwrap(), 0);
                if let Err(error) = stream.sock.socket.shutdown(Shutdown::Both) {
                    assert_eq!(error.kind(), io::ErrorKind::NotConnected);
                }
            });
            let no = || false;
            let received = pki
                .pair(0, 1, SCOPE)
                .connect(
                    address,
                    "peer.ekdys.test",
                    &body,
                    &Control::new(Instant::now(), &no),
                )
                .unwrap();
            assert!(received.is_empty());
            server.join().unwrap();
        });
    }
}
fn records_count_reset(socket: &Records) {
    socket.count.store(0, Ordering::Relaxed);
}

#[test]
fn authenticated_slow_partial_and_disconnected_replies_stay_unknown_then_fresh_calls_recover() {
    let pki = Pki::new();
    for fault in ["silent", "partial", "disconnect"] {
        let listener = TcpListener::bind(local(0)).unwrap();
        let address = match listener.local_addr().unwrap() {
            std::net::SocketAddr::V4(a) => a,
            _ => unreachable!(),
        };
        let config = pki.server_config(1);
        let stopped = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let server = scope.spawn(|| {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut stream = rustls::StreamOwned::new(
                    rustls::ServerConnection::new(config).unwrap(),
                    socket,
                );
                let mut expected = preface();
                stream.read_exact(&mut expected).unwrap();
                assert_eq!(expected, preface());
                stream.write_all(&expected).unwrap();
                stream.flush().unwrap();
                let mut frame = [0; 4 + 16];
                stream.read_exact(&mut frame).unwrap();
                assert_eq!(&frame[..4], &16u32.to_be_bytes());
                assert_eq!(&frame[4..], &[0x5a; 16]);
                match fault {
                    "disconnect" => {
                        stream.sock.shutdown(Shutdown::Both).unwrap();
                    }
                    _ => {
                        if fault == "partial" {
                            stream.write_all(&[0, 0]).unwrap();
                            stream.flush().unwrap();
                        }
                        stopped.store(true, Ordering::Release);
                        // Peer must leave the blocked read using local cancellation.
                        assert!(stream.read(&mut [0; 1]).is_err());
                    }
                }
            });
            let stop = || stopped.load(Ordering::Acquire);
            assert_eq!(
                pki.pair(0, 1, SCOPE)
                    .connect(
                        address,
                        "peer.ekdys.test",
                        &[0x5a; 16],
                        &Control::new(Instant::now(), &stop)
                    )
                    .err(),
                Some("peer_exchange_unknown"),
                "{fault}"
            );
            server.join().unwrap();
        });
        let (a, b) = exchange(&pki, b"fresh", b"after fault");
        assert_eq!(&**a.as_ref().unwrap(), b"after fault");
        assert_eq!(&**b.as_ref().unwrap(), b"fresh");
    }
}
