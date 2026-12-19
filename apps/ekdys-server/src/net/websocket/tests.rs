use super::{INBOUND_BYTES_PER_TURN, InboundByteRate};
const INBOUND_BYTES_PER_SECOND: usize = 256 * 1024;
use std::{
    io::{self, Cursor, Read, Write},
    time::{Duration, Instant},
};

#[test]
fn bounded_read_turn_yields_without_losing_fragments_or_resetting_rate_then_recovers() {
    struct Transport {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
        inbound: InboundByteRate,
    }
    impl Read for Transport {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.inbound.read(out, 0, |out| self.input.read(out))
        }
    }
    impl Write for Transport {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.output.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    // All fragments are already available, with no notification FD or TCP wait
    // to return control to a sender. The total stays below the byte-rate cap.
    let mut wire = vec![0x01, 0x80, 0, 0, 0, 0];
    for _ in 0..12_000 {
        wire.extend_from_slice(&[0x00, 0x80, 0, 0, 0, 0]);
    }
    wire.extend_from_slice(&[0x80, 0x85, 0, 0, 0, 0]);
    wire.extend_from_slice(b"fresh");
    wire.extend_from_slice(&[0x81, 0x84, 0, 0, 0, 0]);
    wire.extend_from_slice(b"next");
    let total = wire.len();
    let mut ws = tungstenite::WebSocket::from_raw_socket(
        Transport {
            input: Cursor::new(wire),
            output: Vec::new(),
            inbound: InboundByteRate::new(Instant::now(), INBOUND_BYTES_PER_SECOND),
        },
        tungstenite::protocol::Role::Server,
        Some(tungstenite::protocol::WebSocketConfig::default().read_buffer_size(16_384)),
    );
    let mut yields = 0;
    loop {
        ws.get_mut().inbound.begin_turn();
        match ws.read() {
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                yields += 1;
                assert!(yields <= 3);
                let consumed = ws.get_ref().input.position() as usize;
                assert_eq!(consumed, yields * INBOUND_BYTES_PER_TURN);
                assert_eq!(ws.get_ref().inbound.used, consumed);
                assert_eq!(ws.get_ref().inbound.turn_remaining, Some(0));
                // Retrying inside the same turn performs no additional read.
                assert!(matches!(ws.read(), Err(tungstenite::Error::Io(error))
                    if error.kind() == io::ErrorKind::WouldBlock));
                assert_eq!(ws.get_ref().input.position() as usize, consumed);
                ws.send(tungstenite::Message::Text(
                    "outbound-between-fragments".into(),
                ))
                .unwrap();
                assert!(!ws.get_ref().output.is_empty());
            }
            Ok(tungstenite::Message::Text(text)) => {
                assert_eq!(text, "fresh");
                break;
            }
            other => panic!("fragmented message did not resume: {other:?}"),
        }
    }
    assert_eq!(yields, 2);
    ws.get_mut().inbound.begin_turn();
    assert_eq!(ws.read().unwrap().into_text().unwrap(), "next");
    assert_eq!(ws.get_ref().input.position() as usize, total);
    assert_eq!(ws.get_ref().inbound.used, total);
    assert!(!ws.get_ref().inbound.exceeded);

    // A new scheduling turn cannot grant extra bytes to the same rate window
    // or revive a terminal rate rejection; EOF and empty reads stay harmless.
    let rate = &mut ws.get_mut().inbound;
    rate.charge(INBOUND_BYTES_PER_SECOND - total, Instant::now())
        .unwrap();
    rate.begin_turn();
    assert_eq!(rate.read(&mut [0; 8], 0, |_| Ok(0)).unwrap(), 0);
    assert!(
        rate.read(&mut [0; 8], 0, |out| {
            assert_eq!(out.len(), 1);
            Ok(1)
        })
        .is_err()
    );
    rate.begin_turn();
    assert_eq!(
        rate.read(&mut [0; 8], 0, |_| panic!("revived rate rejection"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Other
    );
}

#[test]
fn exact_allowance_survives_idle_until_one_actual_extra_byte_arrives() {
    let mut rate = InboundByteRate::new(Instant::now(), INBOUND_BYTES_PER_SECOND);
    let mut source = Cursor::new(vec![7_u8; INBOUND_BYTES_PER_SECOND + 32]);
    let mut out = vec![0; INBOUND_BYTES_PER_SECOND];
    assert_eq!(
        rate.read(&mut out, 0, |out| source.read(out)).unwrap(),
        INBOUND_BYTES_PER_SECOND
    );
    assert!(out.iter().all(|byte| *byte == 7));
    assert_eq!(rate.used, INBOUND_BYTES_PER_SECOND);
    assert!(!rate.exceeded);

    assert_eq!(
        rate.read(&mut out, 0, |out| {
            assert_eq!(out.len(), 1);
            Err(io::ErrorKind::WouldBlock.into())
        })
        .unwrap_err()
        .kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(rate.read(&mut out, 0, |_| Ok(0)).unwrap(), 0);
    assert!(!rate.exceeded);

    assert_eq!(
        rate.read(&mut out, 0, |out| source.read(out))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Other
    );
    assert_eq!(source.position() as usize, INBOUND_BYTES_PER_SECOND + 1);
    assert!(rate.exceeded);
    assert_eq!(
        rate.read(&mut out, 0, |_| panic!(
            "failed connection performed more I/O"
        ))
        .unwrap_err()
        .kind(),
        io::ErrorKind::Other
    );
}

#[test]
fn only_verified_http_prefix_bytes_are_exempt_across_partial_reads() {
    let header = b"HTTPHEAD";
    let frame = [0x01, 0x80, 0, 0, 0, 0];
    let mut source = Cursor::new([header.as_slice(), &frame].concat());
    let mut rate = InboundByteRate::new(Instant::now(), INBOUND_BYTES_PER_SECOND);

    let mut short = [0_u8; 3];
    assert_eq!(
        rate.read(&mut short, header.len(), |out| source.read(out))
            .unwrap(),
        3
    );
    assert_eq!(rate.used, 0);

    let mut out = [0_u8; 8];
    let header_remaining = header.len() - source.position() as usize;
    assert_eq!(
        rate.read(&mut out, header_remaining, |out| source.read(out))
            .unwrap(),
        8
    );
    assert_eq!(rate.used, 3);
    assert_eq!(rate.read(&mut out, 0, |out| source.read(out)).unwrap(), 3);
    assert_eq!(rate.used, frame.len());

    // Subsequent TLS plaintext has no HTTP exemption, even if a prior read
    // returned fewer bytes than the original header length.
    let mut following = Cursor::new(frame);
    assert_eq!(
        rate.read(&mut out, 0, |out| following.read(out)).unwrap(),
        frame.len()
    );
    assert_eq!(rate.used, frame.len() * 2);
}

#[test]
fn combined_http_and_empty_frame_read_cannot_hide_overflow_in_the_prefix() {
    let now = Instant::now();
    let mut rate = InboundByteRate::new(now, INBOUND_BYTES_PER_SECOND);
    rate.charge(INBOUND_BYTES_PER_SECOND - 1, now).unwrap();
    let header = b"HTTPHEAD";
    let frame = [0x01, 0x80, 0, 0, 0, 0];
    let mut source = Cursor::new([header.as_slice(), &frame].concat());
    let mut out = [0_u8; 64];
    assert_eq!(
        rate.read(&mut out, header.len(), |out| source.read(out))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Other
    );
    // The original prefix read is not split into separate HTTP and WS reads.
    // Its overflow is an error, never a successful partial delivery to parser.
    assert_eq!(source.position() as usize, header.len() + 2);
    assert!(rate.exceeded);
}

#[test]
fn empty_buffers_eof_and_io_failures_do_not_consume_or_reset_the_window() {
    let start = Instant::now() - Duration::from_secs(2);
    let mut rate = InboundByteRate::new(start, INBOUND_BYTES_PER_SECOND);
    rate.charge(17, start).unwrap();
    assert_eq!(
        rate.read(&mut [], 0, |_| panic!("empty read touched transport"))
            .unwrap(),
        0
    );
    let mut out = [0_u8; 16];
    assert_eq!(rate.read(&mut out, 0, |_| Ok(0)).unwrap(), 0);
    for kind in [
        io::ErrorKind::WouldBlock,
        io::ErrorKind::TimedOut,
        io::ErrorKind::UnexpectedEof,
    ] {
        assert_eq!(
            rate.read(&mut out, 0, |_| Err(kind.into()))
                .unwrap_err()
                .kind(),
            kind
        );
    }
    assert_eq!(rate.start, start);
    assert_eq!(rate.used, 17);
    assert!(!rate.exceeded);
}

#[test]
fn header_only_reads_do_not_reset_an_expired_window() {
    let start = Instant::now() - Duration::from_secs(2);
    let mut rate = InboundByteRate::new(start, INBOUND_BYTES_PER_SECOND);
    rate.charge(17, start).unwrap();
    let mut source = Cursor::new(b"HTTPHEAD");
    let mut out = [0_u8; 64];
    assert_eq!(rate.read(&mut out, 8, |out| source.read(out)).unwrap(), 8);
    assert_eq!(rate.start, start);
    assert_eq!(rate.used, 17);
    assert!(!rate.exceeded);
}

#[test]
fn bytes_returned_across_the_boundary_belong_to_the_new_window() {
    let start = Instant::now();
    let mut rate = InboundByteRate::new(start, INBOUND_BYTES_PER_SECOND);
    rate.charge(INBOUND_BYTES_PER_SECOND - 1, start).unwrap();
    let before = start + Duration::from_millis(999);
    let returned_at = start + Duration::from_secs(1);
    assert_eq!(rate.remaining(before), 1);
    assert_eq!(rate.remaining(returned_at), INBOUND_BYTES_PER_SECOND);
    // Checking a new window before a read does not commit a reset. A read
    // selected with the old allowance can return two bytes after the boundary.
    assert_eq!(rate.start, start);
    assert_eq!(rate.used, INBOUND_BYTES_PER_SECOND - 1);
    rate.charge(2, returned_at).unwrap();
    assert_eq!(rate.start, returned_at);
    assert_eq!(rate.used, 2);
    rate.charge(INBOUND_BYTES_PER_SECOND - 2, returned_at)
        .unwrap();
    assert_eq!(rate.remaining(returned_at), 0);
    assert!(!rate.exceeded);
}

#[test]
fn normal_fragment_and_control_bytes_share_the_allowance_and_failure_is_terminal() {
    let now = Instant::now();
    let mut rate = InboundByteRate::new(now, INBOUND_BYTES_PER_SECOND);
    // The limiter counts raw plaintext wire bytes without parsing opcodes:
    // a maximum payload with an extended masked header, then a control frame.
    let mut fragment = Cursor::new(vec![1_u8; 16_384 + 8]);
    let mut out = vec![0_u8; 16_384 + 8];
    let fragment_bytes = rate.read(&mut out, 0, |out| fragment.read(out)).unwrap();
    let mut ping = Cursor::new([0x89, 0x80, 0, 0, 0, 0]);
    let control_bytes = rate.read(&mut out, 0, |out| ping.read(out)).unwrap();
    assert_eq!(rate.used, fragment_bytes + control_bytes);

    let mut failed = InboundByteRate::new(now, INBOUND_BYTES_PER_SECOND);
    assert!(failed.charge(INBOUND_BYTES_PER_SECOND + 1, now).is_err());
    assert_eq!(
        failed
            .read(&mut [], 0, |_| panic!(
                "empty failed read touched transport"
            ))
            .unwrap(),
        0
    );
    failed.start = now - Duration::from_secs(2);
    assert_eq!(
        failed
            .read(&mut out, 0, |_| panic!(
                "failed limit reset after one second"
            ))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Other
    );
}

#[test]
fn configured_byte_budget_excludes_http_and_probes_only_one_extra_byte() {
    let mut rate = InboundByteRate::new(Instant::now(), 3);
    let mut out = [0; 16];
    rate.read(&mut out, 2, |buffer| {
        assert_eq!(buffer.len(), 6);
        Ok(5)
    })
    .unwrap();
    assert_eq!(rate.used, 3);
    assert!(
        rate.read(&mut out, 0, |buffer| {
            assert_eq!(buffer.len(), 1);
            Ok(1)
        })
        .is_err()
    );
    let mut large = InboundByteRate::new(Instant::now(), u32::MAX as usize);
    assert_eq!(
        large.read(&mut out, 2, |buffer| Ok(buffer.len())).unwrap(),
        16
    );
}
