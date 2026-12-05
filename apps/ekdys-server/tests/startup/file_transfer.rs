use super::pki::{Pki, SCOPE};
use ekdys_peer::{Control, FILE_TRANSFER_SCOPE, FileContent, FileTransfers, Listener, Traffic};
use ring::digest::{Context, SHA256};
use std::num::NonZeroU64;
use std::{
    io::{self, Read, Write},
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};

const MIB: u64 = 1024 * 1024;

struct Source<'a> {
    remaining: u64,
    block: &'a [u8; 256 * 1024],
}

impl Read for Source<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = buffer
            .len()
            .min(self.block.len())
            .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        buffer[..count].copy_from_slice(&self.block[..count]);
        self.remaining -= count as u64;
        Ok(count)
    }
}

fn fixture(size: u64, block: &[u8; 256 * 1024]) -> FileContent {
    let mut digest = Context::new(&SHA256);
    for _ in 0..size / block.len() as u64 {
        digest.update(block);
    }
    digest.update(&block[..(size % block.len() as u64) as usize]);
    FileContent::new(size, digest.finish().as_ref().try_into().unwrap()).unwrap()
}

#[derive(Default)]
struct Candidate {
    received: u64,
    largest_write: usize,
}

impl Write for Candidate {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.received += bytes.len() as u64;
        self.largest_write = self.largest_write.max(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct TransferResult {
    wire_bytes: u64,
    elapsed: Duration,
}

fn exchange(
    pki: &Pki,
    owners: &FileTransfers,
    client_id: usize,
    size: u64,
    corrupt: bool,
    start: Option<&Barrier>,
) -> TransferResult {
    let mut block: Box<[u8; 256 * 1024]> =
        vec![0; 256 * 1024].into_boxed_slice().try_into().unwrap();
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), block.as_mut_slice()).unwrap();
    let content = fixture(size, &block);
    if corrupt {
        block[0] ^= 1;
    }
    let started = Instant::now();
    let expires = started + Duration::from_secs(90);
    let listener = Listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &Control::new(started, &|| false),
    )
    .unwrap();
    let address = listener.local_addr().unwrap();
    let server = pki.pair(0, client_id, FILE_TRANSFER_SCOPE);
    let client = pki.pair(client_id, 0, FILE_TRANSFER_SCOPE);
    let traffic = Traffic::default();
    let local = FileTransfers::new(1, 1, NonZeroU64::new(size)).unwrap();
    let sent_at = thread::scope(|threads| {
        let receiver = threads.spawn(move || {
            let mut candidate = Candidate::default();
            let accepted = owners
                .admit(*server.peer_sha256(), content, expires, &|| false, &|| {
                    Ok(())
                })
                .unwrap()
                .receive(&listener, server, &mut candidate);
            if accepted.is_ok() {
                assert_eq!(candidate.received, size);
                assert!(candidate.largest_write <= 256 * 1024);
            }
            accepted
        });
        let mut source = Source {
            remaining: size,
            block: &block,
        };
        let transfer = local
            .admit(*client.peer_sha256(), content, expires, &|| false, &|| {
                Ok(())
            })
            .unwrap()
            .with_traffic(&traffic);
        if let Some(start) = start {
            start.wait();
        }
        let sent_at = Instant::now();
        let result = transfer.send(client, address, "peer.ekdys.test", &mut source);
        let received = receiver.join().unwrap();
        if corrupt {
            assert_eq!(result, Err("peer_file_digest_mismatch"));
            assert!(received.is_err());
        } else {
            result.unwrap();
            received.unwrap();
        }
        sent_at
    });
    TransferResult {
        wire_bytes: traffic.take_sample().uploaded,
        elapsed: sent_at.elapsed(),
    }
}

#[test]
fn binary_transfer_checks_the_complete_body_and_releases_capacity_after_failure() {
    let pki = Pki::new();
    let owners = FileTransfers::new(2, 1, NonZeroU64::new(2 * MIB)).unwrap();
    exchange(&pki, &owners, 1, MIB + 19, true, None);
    exchange(&pki, &owners, 1, MIB + 19, false, None);
}

#[test]
fn changed_limit_and_inconsistent_source_lengths_never_finish_a_candidate() {
    let pki = Pki::new();
    let block = [19; 256 * 1024];
    let size = MIB + 1;
    let content = fixture(size, &block);
    let owners = FileTransfers::new(2, 1, NonZeroU64::new(size)).unwrap();
    for (length, lower_limit) in [
        (size + 1, false),
        (size - 1, false),
        (size, true),
        (size, false),
    ] {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(10);
        let listener = Listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            &Control::new(now, &|| false),
        )
        .unwrap();
        let address = listener.local_addr().unwrap();
        let receiving = pki.pair(0, 1, FILE_TRANSFER_SCOPE);
        let sending = pki.pair(1, 0, FILE_TRANSFER_SCOPE);
        let local = FileTransfers::new(1, 1, None).unwrap();
        owners.set_max_bytes(NonZeroU64::new(size));
        thread::scope(|scope| {
            let owners = &owners;
            let receiver = scope.spawn(move || {
                let count = std::cell::Cell::new(0);
                struct Sink<'a>(&'a std::cell::Cell<u64>);
                impl Write for Sink<'_> {
                    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                        self.0.set(self.0.get() + bytes.len() as u64);
                        Ok(bytes.len())
                    }
                    fn flush(&mut self) -> io::Result<()> {
                        Ok(())
                    }
                }
                let recheck = || {
                    if lower_limit && count.get() > 0 {
                        owners.set_max_bytes(NonZeroU64::new(count.get()));
                    }
                    Ok(())
                };
                let receipt = owners
                    .admit(
                        *receiving.peer_sha256(),
                        content,
                        deadline,
                        &|| false,
                        &recheck,
                    )
                    .unwrap()
                    .receive(&listener, receiving, &mut Sink(&count));
                (receipt, count.get())
            });
            let sent = local
                .admit(
                    *sending.peer_sha256(),
                    content,
                    deadline,
                    &|| false,
                    &|| Ok(()),
                )
                .unwrap()
                .send(
                    sending,
                    address,
                    "peer.ekdys.test",
                    &mut Source {
                        remaining: length,
                        block: &block,
                    },
                );
            let (receipt, accepted) = receiver.join().unwrap();
            assert!(accepted <= size);
            if lower_limit {
                assert_eq!(receipt, Err("file_transfer_too_large"));
                assert_eq!(accepted, 256 * 1024);
                assert!(sent.is_err());
            } else if length != size {
                assert!(sent.is_err() && receipt.is_err());
            } else {
                sent.unwrap();
                receipt.unwrap();
                assert_eq!(accepted, size);
            }
        });
    }
}

#[test]
#[ignore = "transfers over 2 GiB through IPv4 loopback TLS"]
fn two_parallel_gibibyte_binary_transfers_keep_transport_overhead_bounded() {
    let pki = Pki::new();
    let size = 1025 * MIB + 1;
    let owners = FileTransfers::new(2, 1, NonZeroU64::new(size)).unwrap();
    let start = Barrier::new(3);
    let now = Instant::now();
    let listener = Listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &Control::new(now, &|| false),
    )
    .unwrap();
    let address = listener.local_addr().unwrap();
    let requests = 32;
    let (first, second) = thread::scope(|threads| {
        let first = threads.spawn(|| exchange(&pki, &owners, 1, size, false, Some(&start)));
        let second = threads.spawn(|| exchange(&pki, &owners, 2, size, false, Some(&start)));
        let responder = threads.spawn(|| {
            listener
                .converse(
                    pki.pair(0, 1, SCOPE),
                    &Control::new(now, &|| false),
                    |wire| {
                        for _ in 0..requests {
                            assert_eq!(wire.receive()?.as_slice(), b"ping");
                            wire.send(b"pong")?;
                        }
                        Ok(())
                    },
                )
                .unwrap();
        });
        pki.pair(1, 0, SCOPE)
            .converse(
                address,
                "peer.ekdys.test",
                &Control::new(now, &|| false),
                |wire| {
                    start.wait();
                    let mut latencies = Vec::new();
                    for _ in 0..requests {
                        thread::sleep(Duration::from_millis(5));
                        let before = Instant::now();
                        wire.send(b"ping")?;
                        assert_eq!(wire.receive()?.as_slice(), b"pong");
                        latencies.push(before.elapsed());
                    }
                    latencies.sort();
                    eprintln!(
                        "control_requests={requests} median={:?} max={:?}",
                        latencies[requests / 2],
                        latencies.last().unwrap()
                    );
                    Ok(())
                },
            )
            .unwrap();
        responder.join().unwrap();
        (first.join().unwrap(), second.join().unwrap())
    });
    for TransferResult {
        wire_bytes,
        elapsed,
    } in [first, second]
    {
        assert!(wire_bytes >= size && wire_bytes - size <= size / 100);
        eprintln!("payload={size} tls={wire_bytes} elapsed={elapsed:?}");
    }
}

#[test]
#[ignore = "streams across the 32 bit length boundary"]
fn file_larger_than_four_gib_uses_the_same_buffers() {
    let size = 4 * 1024 * MIB + 19;
    let result = exchange(
        &Pki::new(),
        &FileTransfers::new(1, 1, None).unwrap(),
        1,
        size,
        false,
        None,
    );
    eprintln!(
        "payload={size} tls={} elapsed={:?}",
        result.wire_bytes, result.elapsed
    );
    assert!(result.wire_bytes >= size && result.wire_bytes - size <= size / 100);
}
