use super::{framing::read_response, *};

#[test]
fn streamed_artifacts_require_exact_bytes_and_eof_even_across_short_reads() {
    let control = TestControl::new(&|| false);
    let fixed = b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nabcdef";
    let chunked =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n4\r\ncdef\r\n0\r\n\r\n";
    for wire in [fixed.as_slice(), chunked.as_slice()] {
        for fragment in [1, 3, 1024] {
            let read = |bytes: &[u8], request: usize| {
                framing::read_get(
                    &mut Fragmented { bytes, fragment },
                    6,
                    &control,
                    Mode::GithubAsset,
                    |body| {
                        let mut result = vec![0; request];
                        for part in result.chunks_mut(3) {
                            body.read_exact(part)?;
                        }
                        Ok(result)
                    },
                )
            };
            assert!(matches!(read(wire, 6), Ok(Response::Body(data)) if data == b"abcdef"));
            for request in [5, 7] {
                assert_eq!(read(wire, request).err(), Some("https_http_invalid"));
            }
            assert_eq!(
                read(&wire[..wire.len() - 1], 6).err(),
                Some("https_http_invalid")
            );
            assert_eq!(
                read(&[wire, b"!"].concat(), 6).err(),
                Some("https_http_invalid")
            );
        }
    }
}

#[test]
fn only_the_asset_reports_progress_across_a_github_redirect() {
    let control = TestControl::new(&|| false);
    let redirect = b"HTTP/1.1 302 Found\r\nLocation: https://release-assets.githubusercontent.com/a\r\nContent-Length: 3\r\n\r\nabc";
    let read = |mut bytes: &[u8], mode| {
        framing::read_get::<()>(&mut bytes, 6, &control, mode, |_| {
            panic!("redirect body reached artifact")
        })
    };
    assert_eq!(
        read(redirect, Mode::Strict).err(),
        Some("https_http_rejected")
    );
    assert_eq!(
        read(&redirect[..redirect.len() - 1], Mode::GithubAsset).err(),
        Some("https_http_invalid")
    );
    assert_eq!(
        read(&[redirect.as_slice(), b"!"].concat(), Mode::GithubAsset).err(),
        Some("https_http_invalid")
    );
    assert!(matches!(
        read(redirect, Mode::GithubAsset),
        Ok(Response::Redirect(_))
    ));
    let chunked = b"HTTP/1.1 302 Found\r\nLocation: https://release-assets.githubusercontent.com/a\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n";
    assert!(matches!(
        read(chunked, Mode::GithubAsset),
        Ok(Response::Redirect(_))
    ));
    let asset = b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nabcdef";
    assert!(matches!(
        read_response_mode(&mut asset.as_slice(), 6, &control, Mode::GithubMetadata),
        Ok(Response::Body(_))
    ));
    assert_eq!(control.activity.get(), 0);
    assert!(control.progress.borrow().is_empty());

    assert_eq!(
        read_response(&mut asset.as_slice(), 6, &control).unwrap(),
        b"abcdef"
    );
    assert_eq!(control.activity.get(), 1);
    assert_eq!(*control.progress.borrow(), [(6, Some(6))]);
}

#[test]
fn fragmentation_uses_the_same_byte_budget_for_streamed_and_collected_bodies() {
    let control = TestControl::new(&|| false);
    let mut wire = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    const COUNT: usize = 4097;
    for _ in 0..COUNT {
        wire.extend_from_slice(b"1\r\nx\r\n");
    }
    wire.extend_from_slice(b"0\r\n\r\n");
    let result = framing::read_get(
        &mut wire.as_slice(),
        COUNT,
        &control,
        Mode::GithubAsset,
        |body| {
            let mut data = [0; COUNT];
            body.read_exact(&mut data)?;
            Ok(data)
        },
    );
    assert!(matches!(result, Ok(Response::Body(data)) if data == [b'x'; COUNT]));
    assert_eq!(control.activity.get(), COUNT);
    assert_eq!(control.progress.borrow().last(), Some(&(COUNT, None)));
    assert_eq!(
        read_body(&mut wire.as_slice(), COUNT, &control, |_| Ok(()))
            .unwrap()
            .as_slice(),
        &[b'x'; COUNT],
    );
    assert_eq!(
        read_body(&mut wire.as_slice(), COUNT - 1, &control, |_| Ok(())).err(),
        Some("https_download_too_large")
    );
    assert_eq!(control.activity.get(), COUNT);
}

#[test]
fn small_chunks_share_transport_reads_and_validate_buffered_eof() {
    struct CountReads<'a> {
        input: &'a [u8],
        calls: usize,
    }

    impl Read for CountReads<'_> {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            self.calls += 1;
            self.input.read(output)
        }
    }

    let mut wire = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    const CHUNKS: usize = 2048;
    for _ in 0..CHUNKS {
        wire.extend_from_slice(b"1\r\nx\r\n");
    }
    wire.extend_from_slice(b"0\r\n\r\n");
    let mut transport = CountReads {
        input: &wire,
        calls: 0,
    };
    let control = TestControl::new(&|| false);
    let body = read_body(&mut transport, CHUNKS, &control, |_| Ok(())).unwrap();
    assert_eq!(body.as_slice(), vec![b'x'; CHUNKS]);
    // One bounded header read, full buffer refills and the final EOF probe.
    let expected = 2 + (wire.len() - 1024).div_ceil(HEADER_LIMIT);
    assert_eq!(transport.calls, expected);
    wire.push(b'x');
    for fragment in [1, 7, 1024, HEADER_LIMIT] {
        let mut transport = Fragmented {
            bytes: &wire,
            fragment,
        };
        assert_eq!(
            read_body(&mut transport, CHUNKS, &control, |_| Ok(())).unwrap_err(),
            "https_http_invalid"
        );
    }
}

#[test]
fn private_chunked_body_is_delivered_only_after_the_final_eof() {
    let control = TestControl::new(&|| false);
    let mut wire = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    let mut expected = Vec::new();
    for size in [1, 3, 12, 64, 256, 1024] {
        wire.extend_from_slice(format!("{size:x}\r\n").as_bytes());
        let chunk = vec![b'x'; size];
        expected.extend_from_slice(&chunk);
        wire.extend_from_slice(&chunk);
        wire.extend_from_slice(b"\r\n");
    }
    wire.extend_from_slice(b"0\r\n\r\n");
    let read = |bytes: &[u8]| {
        read_body(
            &mut io::Cursor::new(bytes),
            expected.len(),
            &control,
            |_| Ok(()),
        )
    };
    wire.push(b'x');
    assert_eq!(read(&wire).unwrap_err(), "https_http_invalid");
    wire.pop();
    let body: zeroize::Zeroizing<Vec<u8>> = read(&wire).unwrap();
    assert_eq!(*body, expected);
}

#[test]
fn github_only_chunk_framing_and_single_redirect_are_bounded_and_strict_callers_keep_rejecting() {
    let control = TestControl::new(&|| false);
    let raw =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1\r\nc\r\n0\r\n\r\n";
    assert_eq!(
        read_response(&mut io::Cursor::new(raw), 3, &control),
        Err("https_encoding_rejected")
    );
    assert!(
        matches!(read_response_mode(&mut io::Cursor::new(raw),3,&control,Mode::GithubMetadata).unwrap(),Response::Body(b) if b==b"abc")
    );
    for body in [
        b"4\r\nabcd\r\n0\r\n\r\n".as_slice(),
        b"1;extension\r\na\r\n0\r\n\r\n",
        b"1\r\na\r\n0\r\nX: y\r\n\r\n",
        b"1\r\na\r\n0\r\n\r\nx",
        b"1\r\na!\n0\r\n\r\n",
    ] {
        let bytes = [
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".as_slice(),
            body,
        ]
        .concat();
        assert!(
            read_response_mode(
                &mut io::Cursor::new(bytes),
                3,
                &control,
                Mode::GithubMetadata
            )
            .is_err()
        );
    }
    let ambiguous =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n0\r\n\r\n";
    assert!(
        read_response_mode(
            &mut io::Cursor::new(ambiguous),
            3,
            &control,
            Mode::GithubMetadata
        )
        .is_err()
    );
    let redirect=b"HTTP/1.1 302 Found\r\nLocation: https://release-assets.githubusercontent.com/a\r\nContent-Length: 0\r\n\r\n";
    assert!(
        read_response_mode(
            &mut io::Cursor::new(redirect),
            3,
            &control,
            Mode::GithubMetadata
        )
        .is_err()
    );
    assert!(matches!(
        read_response_mode(
            &mut io::Cursor::new(redirect),
            3,
            &control,
            Mode::GithubAsset
        )
        .unwrap(),
        Response::Redirect(_)
    ));
    assert!(
        read_response_mode(
            &mut io::Cursor::new(
                b"HTTP/1.1 302 Found\r\nLocation: a\r\nLocation: b\r\nContent-Length: 0\r\n\r\n"
            ),
            3,
            &control,
            Mode::GithubAsset
        )
        .is_err()
    );
}
use std::{
    cell::{Cell, RefCell},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
struct TestControl<'a> {
    deadline: Instant,
    cancelled: &'a dyn Fn() -> bool,
    activity: Cell<usize>,
    progress: RefCell<Vec<(usize, Option<usize>)>>,
}
impl<'a> TestControl<'a> {
    fn new(cancelled: &'a dyn Fn() -> bool) -> Self {
        Self::until(Instant::now() + Duration::from_secs(15), cancelled)
    }
    fn until(deadline: Instant, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            deadline,
            cancelled,
            activity: Cell::new(0),
            progress: RefCell::default(),
        }
    }
}
impl Control for TestControl<'_> {
    fn deadline(&self) -> Instant {
        self.deadline
    }
    fn body_progress(&self, received: usize, total: Option<usize>) -> Result<(), &'static str> {
        self.activity.set(self.activity.get() + 1);
        self.progress.borrow_mut().push((received, total));
        Ok(())
    }
    fn check(&self) -> Result<(), &'static str> {
        if (self.cancelled)() {
            Err("test_cancelled")
        } else if Instant::now() >= self.deadline {
            Err("test_deadline_exceeded")
        } else {
            Ok(())
        }
    }
}
struct Fragmented<'a> {
    bytes: &'a [u8],
    fragment: usize,
}

impl Read for Fragmented<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = output.len().min(self.fragment);
        self.bytes.read(&mut output[..count])
    }
}

#[test]
fn fragmented_header_body_limits_and_eof_preserve_binary_bytes() {
    let body: Vec<u8> = (0..128 * 1024).map(|n| n as u8).collect();
    let control = TestControl::new(&|| false);
    for size in [0, 1, 1023, body.len()] {
        let mut response =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n").into_bytes();
        response.extend_from_slice(&body[..size]);
        for fragment in [1, 3, 997, 1024, 8192] {
            let mut input = Fragmented {
                bytes: &response,
                fragment,
            };
            assert_eq!(
                read_response(&mut input, size, &control).unwrap(),
                &body[..size]
            );
            let mut trailing = response.clone();
            trailing.push(0);
            assert_eq!(
                read_response(
                    &mut Fragmented {
                        bytes: &trailing,
                        fragment
                    },
                    size,
                    &control
                ),
                Err("https_http_invalid")
            );
            if size != 0 {
                assert_eq!(
                    read_response(
                        &mut Fragmented {
                            bytes: &response[..response.len() - 1],
                            fragment
                        },
                        size,
                        &control
                    ),
                    Err("https_http_invalid")
                );
            }
        }
    }
    // The delimiter can end at the exact budget, including across read edges.
    let prefix = b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nX-Padding: ";
    for extra in [0, 1] {
        let mut response = prefix.to_vec();
        response.resize(HEADER_LIMIT - 4 + extra, b'x');
        response.extend_from_slice(b"\r\n\r\nx");
        for fragment in [1, 997, 1024] {
            let result = read_response(
                &mut Fragmented {
                    bytes: &response,
                    fragment,
                },
                1,
                &control,
            );
            if extra == 0 {
                assert_eq!(result.unwrap(), b"x");
            } else {
                assert_eq!(result, Err("https_http_invalid"));
            }
        }
    }
}

#[test]
fn cancellation_during_body_or_eof_never_delivers_partial_bytes() {
    struct CancelAt<'a> {
        input: io::Cursor<Vec<u8>>,
        cancelled: &'a Cell<bool>,
        at: u64,
    }
    impl Read for CancelAt<'_> {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let count = self.input.read(output)?;
            if self.input.position() >= self.at {
                self.cancelled.set(true);
            }
            Ok(count)
        }
    }
    let response = [
        b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\n\r\n".as_slice(),
        &[b'x'; 4096],
    ]
    .concat();
    for at in [1024, response.len() as u64] {
        let cancelled = Cell::new(false);
        let observe = || cancelled.get();
        let control = TestControl::new(&observe);
        let mut input = CancelAt {
            input: io::Cursor::new(response.clone()),
            cancelled: &cancelled,
            at,
        };
        assert_eq!(
            read_response(&mut input, 4096, &control),
            Err("test_cancelled")
        );
    }
    assert_eq!(
        response_for_test(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
            2,
            &TestControl::new(&|| false)
        )
        .unwrap(),
        b"ok"
    );
}

#[test]
fn real_tcp_short_timeouts_cancel_and_original_deadline_then_recover() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else {
        unreachable!("IPv4 fixture");
    };
    let control = TestControl::new(&|| false);
    let socket = tcp::connect(
        address,
        control.deadline(),
        &|| control.check(),
        "test_connect_failed",
    )
    .unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    peer.set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let observe = || cancelled.load(Ordering::Acquire);
    let control = TestControl::new(&observe);
    let mut connection = Connection {
        socket,
        control: &control,
        #[cfg(unix)]
        read_timeout: None,
        #[cfg(unix)]
        write_timeout: None,
    };
    let signal = cancelled.clone();
    let owner = thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        peer.write_all(b"ready").unwrap();
        let mut ack = [0; 1];
        peer.read_exact(&mut ack).unwrap();
        assert_eq!(ack, [b'!']);
        signal.store(true, Ordering::Release);
        // Keep the connection open while the client observes cancellation.
        peer.read_exact(&mut ack).unwrap();
        assert_eq!(ack, [b'r']);
    });
    let mut received = [0; 5];
    connection.read_exact(&mut received).unwrap();
    assert_eq!(&received, b"ready");
    #[cfg(unix)]
    {
        assert!(connection.socket.read_timeout().unwrap().is_some());
        assert_eq!(connection.socket.write_timeout().unwrap(), None);
    }
    connection.write_all(b"!").unwrap();
    #[cfg(unix)]
    assert!(connection.socket.write_timeout().unwrap().is_some());
    assert_eq!(
        connection.read(&mut received).unwrap_err().to_string(),
        "test_cancelled"
    );
    cancelled.store(false, Ordering::Release);
    let expired = TestControl::until(Instant::now() + Duration::from_millis(80), &|| false);
    connection.control = &expired;
    assert_eq!(
        connection.read(&mut received).unwrap_err().to_string(),
        "test_deadline_exceeded"
    );
    // A fresh, legal operation on the same underlying socket remains possible.
    connection.control = &control;
    connection.write_all(b"r").unwrap();
    owner.join().unwrap();
}

#[test]
fn json_request_headers_preserve_ownership_of_http_framing() {
    assert!(super::valid_json_headers(&[
        ("authorization", "Bearer synthetic"),
        ("x-example-version", "1"),
    ]));
    for rejected in [
        &[("Host", "other.example")][..],
        &[("Transfer-Encoding", "chunked")],
        &[("x-key", "key\r\nHost: other.example")],
        &[("x-key", "one"), ("X-KEY", "two")],
    ] {
        assert!(!super::valid_json_headers(rejected));
    }
}
