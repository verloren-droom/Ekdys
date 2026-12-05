//! Exercise the same native entry points shipped in the client.
use super::{Pki, Process};
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_private::{envelope::ConfidentialKey, stream::SealedReader};
use ring::digest::{Context, SHA256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    net::SocketAddrV4,
    os::{
        fd::OwnedFd,
        unix::{fs::OpenOptionsExt, net::UnixStream},
    },
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

struct Operation {
    owner: Process,
    control: UnixStream,
    address: SocketAddrV4,
}

impl Operation {
    fn finish(self, digest: [u8; 32]) {
        assert!(self.finish_with_progress(digest).is_empty());
    }

    fn finish_with_progress(mut self, digest: [u8; 32]) -> Vec<[u64; 3]> {
        let mut samples = Vec::new();
        loop {
            let mut header = [0; 5];
            self.control.read_exact(&mut header).unwrap();
            if header == [12, 0, 0, 0, 24] {
                let mut raw = [0; 24];
                self.control.read_exact(&mut raw).unwrap();
                samples.push(std::array::from_fn(|i| {
                    u64::from_be_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap())
                }));
                continue;
            }
            assert_eq!(header, [11, 0, 0, 0, 32]);
            let mut received = [0; 32];
            self.control.read_exact(&mut received).unwrap();
            assert_eq!(received, digest);
            break;
        }
        assert!(self.owner.0.take().unwrap().wait().unwrap().success());
        samples
    }
}

struct Selection<'a> {
    pki: &'a Pki,
    client: usize,
    size: u64,
    digest: [u8; 32],
}

impl Selection<'_> {
    fn start(&self, mode: &str, address: SocketAddrV4, file: File) -> Operation {
        self.start_selected(mode, address, file, None, false)
    }

    fn start_selected(
        &self,
        mode: &str,
        address: SocketAddrV4,
        file: File,
        repair: Option<&std::path::Path>,
        progress: bool,
    ) -> Operation {
        let receiving = mode != "send";
        let (mut control, input) = UnixStream::pair().unwrap();
        control
            .set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        control
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (local, remote) = if receiving {
            (0, self.client)
        } else {
            (self.client, 0)
        };
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"));
        command.args(["p2p", "file", mode, &address.to_string()]);
        if !receiving {
            command.arg("peer.ekdys.test");
        }
        let pin = self.pki.pin(remote);
        command.arg(&pin);
        if progress {
            command.arg("--progress");
        }
        let owner = Process(Some(
            command
                .stdin(Stdio::from(OwnedFd::from(input)))
                .stdout(file)
                .spawn()
                .unwrap(),
        ));
        let private = self.pki.key(local);
        let fields = [
            self.pki.root.as_slice(),
            self.pki.crls.as_slice(),
            self.pki.chain(local),
            &private,
        ];
        for field in fields {
            control
                .write_all(&(field.len() as u32).to_be_bytes())
                .unwrap();
        }
        for field in fields {
            control.write_all(field).unwrap();
        }
        control
            .write_all(&parse_hex::<32>(&super::hash(&self.pki.crls)).unwrap())
            .unwrap();
        control.write_all(&self.size.to_be_bytes()).unwrap();
        control.write_all(&self.digest).unwrap();
        control.write_all(&60u32.to_be_bytes()).unwrap();
        if receiving {
            control.write_all(&[7; 32]).unwrap();
            if let Some(source) = repair {
                let bytes = source.as_os_str().as_encoded_bytes();
                control
                    .write_all(&(bytes.len() as u16).to_be_bytes())
                    .unwrap();
                control.write_all(bytes).unwrap();
            }
        }
        let mut header = [0; 5];
        control.read_exact(&mut header).unwrap();
        assert_eq!(header[0], 10);
        let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        assert!(length <= 4096);
        let mut json = vec![0; length];
        control.read_exact(&mut json).unwrap();
        let approval: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(approval["sha256"], encode_hex(&self.digest));
        assert_eq!(approval["bytes"], self.size.to_string());
        assert_eq!(approval["address"], address.to_string());
        assert_eq!(approval["peer"], pin);
        assert_eq!(approval["mode"], mode);
        if progress {
            assert_eq!(approval["progress"], true);
        }
        if let Some(path) = repair {
            use std::os::unix::fs::MetadataExt;
            let stat = path.metadata().unwrap();
            assert_eq!(approval["sourceInode"], stat.ino().to_string());
            assert_eq!(approval["sourceDevice"], stat.dev().to_string());
        }
        let mut challenge = [0; 32];
        control.read_exact(&mut challenge).unwrap();
        control.write_all(&challenge).unwrap();
        let mut ready = [0; 7];
        control.read_exact(&mut ready).unwrap();
        assert_eq!(&ready[..5], &[2, 127, 0, 0, 1]);
        let port = u16::from_be_bytes(ready[5..].try_into().unwrap());
        Operation {
            owner,
            control,
            address: SocketAddrV4::new(*address.ip(), port),
        }
    }
}

fn digest_of(source: &mut dyn Read) -> [u8; 32] {
    let mut ctx = Context::new(&SHA256);
    let mut bytes = vec![0; 256 * 1024];
    loop {
        let read = source.read(&mut bytes).unwrap();
        if read == 0 {
            break;
        }
        ctx.update(&bytes[..read]);
    }
    ctx.finish().as_ref().try_into().unwrap()
}

fn round_trip(pki: &Pki, client: usize, size: u64) {
    let source = pki.record_path(&format!("source-{client}"));
    let sealed = pki.record_path(&format!("candidate-{client}"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&source)
        .unwrap();
    let signature = vec![client as u8; 64];
    file.write_all(&signature).unwrap();
    file.set_len(size).unwrap();
    drop(file);
    let digest = digest_of(&mut File::open(&source).unwrap());
    let selected = Selection {
        pki,
        client,
        size,
        digest,
    };
    let candidate = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&sealed)
        .unwrap();
    let start = Instant::now();
    let receiver = selected.start("receive", "127.0.0.1:0".parse().unwrap(), candidate);
    let sender = selected.start("send", receiver.address, File::open(&source).unwrap());
    sender.finish(digest);
    receiver.finish(digest);
    let elapsed = start.elapsed();
    let file = File::open(&sealed).unwrap();
    assert!(file.metadata().unwrap().len() > size);
    let key = ConfidentialKey::new(Zeroizing::new([7; 32]));
    assert_eq!(
        digest_of(&mut SealedReader::new(file, &key, &digest, size)),
        digest
    );
    eprintln!(
        "native pair {client} bytes={size} transfer_and_sync={elapsed:?} with_verified_readback={:?}",
        start.elapsed()
    );
}

#[test]
fn native_transfer_checks_and_synchronizes_encrypted_file() {
    round_trip(&Pki::new(), 1, 1024 * 1024 + 17);
}

#[test]
#[ignore = "writes and verifies two GiB of encrypted candidates on disk"]
fn concurrent_native_files_above_one_gib() {
    let pki = Pki::new();
    std::thread::scope(|scope| {
        let one = scope.spawn(|| round_trip(&pki, 1, 1025 * 1024 * 1024 + 1));
        round_trip(&pki, 2, 1025 * 1024 * 1024 + 9);
        one.join().unwrap();
    });
}

#[test]
fn a_fresh_native_receiver_resumes_an_interrupted_encrypted_candidate() {
    use ekdys_peer::{FILE_TRANSFER_SCOPE, FileContent, FileTransfers, Traffic};
    const BLOCK: usize = 256 * 1024;
    let pki = Pki::new();
    let data = (0..(20 * BLOCK + 37))
        .map(|n| (n % 251) as u8)
        .collect::<Vec<_>>();
    let digest = ring::digest::digest(&SHA256, &data)
        .as_ref()
        .try_into()
        .unwrap();
    let size = data.len() as u64;
    let selected = Selection {
        pki: &pki,
        client: 1,
        size,
        digest,
    };
    let path = pki.record_path("interrupted-candidate");
    let candidate = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    let mut receiver = selected.start("receive", "127.0.0.1:0".parse().unwrap(), candidate);
    let content = FileContent::new(size, digest).unwrap();
    let slots = FileTransfers::new(1, 1, std::num::NonZeroU64::new(size)).unwrap();
    let send = |address, source: &[u8], traffic: &Traffic| {
        let pairing = pki.pair(1, 0, FILE_TRANSFER_SCOPE);
        slots
            .admit(
                *pairing.peer_sha256(),
                content,
                Instant::now() + Duration::from_secs(30),
                &|| false,
                &|| Ok(()),
            )
            .unwrap()
            .with_traffic(traffic)
            .send(pairing, address, "peer.ekdys.test", &mut &source[..])
    };
    // Lose the original connection before its body and finish frame are complete.
    assert!(
        send(
            receiver.address,
            &data[..12 * BLOCK + 7],
            &Traffic::default()
        )
        .is_err()
    );
    assert!(!receiver.owner.0.take().unwrap().wait().unwrap().success());
    drop(receiver);
    let stored = std::fs::metadata(&path).unwrap().len();
    let key = ConfidentialKey::new(Zeroizing::new([7; 32]));
    let mut resumed_bytes = 0u64;
    ekdys_private::stream::SealedWriter::resume(
        File::open(&path).unwrap(),
        &key,
        &digest,
        size,
        |bytes| {
            resumed_bytes += bytes.len() as u64;
            Ok(())
        },
    )
    .unwrap();
    assert!((8 * BLOCK as u64..=12 * BLOCK as u64).contains(&resumed_bytes));
    let resume = || {
        selected.start(
            "resume-receive",
            "127.0.0.1:0".parse().unwrap(),
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .unwrap(),
        )
    };
    let mut failed = resume();
    let mut changed = data.clone();
    changed[0] ^= 1;
    assert_eq!(
        send(failed.address, &changed, &Traffic::default()),
        Err("peer_file_checkpoint_mismatch")
    );
    assert!(!failed.owner.0.take().unwrap().wait().unwrap().success());
    drop(failed);
    assert_eq!(std::fs::metadata(&path).unwrap().len(), stored);
    let receiver = resume();
    let traffic = Traffic::default();
    send(receiver.address, &data, &traffic).unwrap();
    receiver.finish(digest);
    let wire = traffic.take_sample().uploaded;
    assert!(wire >= size - resumed_bytes && wire < size - resumed_bytes + 32 * 1024);
    let key = ConfidentialKey::new(Zeroizing::new([7; 32]));
    let mut readback = Vec::new();
    SealedReader::new(File::open(&path).unwrap(), &key, &digest, size)
        .read_to_end(&mut readback)
        .unwrap();
    assert_eq!(readback, data);
    // The receipt may have been lost after the last complete record.
    let receiver = resume();
    let traffic = Traffic::default();
    send(receiver.address, &data, &traffic).unwrap();
    receiver.finish(digest);
    assert!(traffic.take_sample().uploaded < 16 * 1024);
    eprintln!(
        "native resume total={size} authenticated_prefix={resumed_bytes} suffix={} tls_upload={wire}",
        size - resumed_bytes
    );
}

#[test]
#[ignore = "resumes a partially received GiB file on disk"]
fn resumes_a_gib_file_without_resending_the_verified_prefix() {
    use ekdys_peer::{FILE_TRANSFER_SCOPE, FileContent, FileTransfers, Traffic};
    let pki = Pki::new();
    let size = 1025 * 1024 * 1024 + 19;
    let expected_prefix = 768 * 1024 * 1024;
    let source_path = pki.record_path("large-source");
    let mut source = File::create_new(&source_path).unwrap();
    source.write_all(b"large resume fixture").unwrap();
    source.set_len(size).unwrap();
    drop(source);
    let digest = digest_of(&mut File::open(&source_path).unwrap());
    let content = FileContent::new(size, digest).unwrap();
    let selected = Selection {
        pki: &pki,
        client: 1,
        size,
        digest,
    };
    let path = pki.record_path("large-candidate");
    let slots = FileTransfers::new(1, 1, std::num::NonZeroU64::new(size)).unwrap();
    for (first, mode) in [(true, "receive"), (false, "resume-receive")] {
        let mut receiver = selected.start(
            mode,
            "127.0.0.1:0".parse().unwrap(),
            OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(first)
                .mode(0o600)
                .open(&path)
                .unwrap(),
        );
        let peer = pki.pair(1, 0, FILE_TRANSFER_SCOPE);
        let traffic = Traffic::default();
        let selected_bytes = if first { expected_prefix + 17 } else { size };
        let result = slots
            .admit(
                *peer.peer_sha256(),
                content,
                Instant::now() + Duration::from_secs(120),
                &|| false,
                &|| Ok(()),
            )
            .unwrap()
            .with_traffic(&traffic)
            .send(
                peer,
                receiver.address,
                "peer.ekdys.test",
                &mut File::open(&source_path).unwrap().take(selected_bytes),
            );
        if first {
            assert!(result.is_err());
            assert!(!receiver.owner.0.take().unwrap().wait().unwrap().success());
        } else {
            result.unwrap();
            receiver.finish(digest);
            let wire = traffic.take_sample().uploaded;
            assert!(
                (size - expected_prefix..size - expected_prefix + 2 * 1024 * 1024).contains(&wire)
            );
            eprintln!(
                "large resume total={size} suffix={} tls_upload={wire}",
                size - expected_prefix
            );
        }
    }
    let key = ConfidentialKey::new(Zeroizing::new([7; 32]));
    assert_eq!(
        digest_of(&mut SealedReader::new(
            File::open(path).unwrap(),
            &key,
            &digest,
            size
        )),
        digest
    );
}

#[test]
fn repairs_to_a_new_candidate_and_reports_reused_and_transmitted_bytes() {
    use ekdys_private::stream::SealedWriter;
    let pki = Pki::new();
    let block = 256 * 1024;
    let data = vec![31; block * 3 + 17];
    let size = data.len() as u64;
    let digest = digest_of(&mut data.as_slice());
    let old = pki.record_path("damaged");
    let destination = pki.record_path("new");
    let source = pki.record_path("source");
    std::fs::write(&source, &data).unwrap();
    let key = ConfidentialKey::new(Zeroizing::new([7; 32]));
    let mut sealed = SealedWriter::new(Vec::new(), &key, &digest, size);
    sealed.write_all(&data).unwrap();
    let mut damaged = sealed.finish().unwrap();
    damaged[block + block / 2] ^= 1;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&old)
        .unwrap()
        .write_all(&damaged)
        .unwrap();
    let selected = Selection {
        pki: &pki,
        client: 1,
        size,
        digest,
    };
    let recv = selected.start_selected(
        "repair-receive",
        "127.0.0.1:0".parse().unwrap(),
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&destination)
            .unwrap(),
        Some(&old),
        true,
    );
    let send = selected.start_selected(
        "send",
        recv.address,
        File::open(source).unwrap(),
        None,
        true,
    );
    for rows in [
        send.finish_with_progress(digest),
        recv.finish_with_progress(digest),
    ] {
        assert_eq!(rows.first(), Some(&[size, block as u64, 0]));
        assert_eq!(
            rows.last(),
            Some(&[size, block as u64, size - block as u64])
        );
        assert!(rows.windows(2).all(|w| w[0][2] < w[1][2]));
    }
    assert_eq!(std::fs::read(old).unwrap(), damaged);
    assert_eq!(
        digest_of(&mut SealedReader::new(
            File::open(destination).unwrap(),
            &key,
            &digest,
            size
        )),
        digest
    );
}

#[test]
fn an_unaligned_stream_prefix_survives_full_storage_and_fresh_admission_checks_the_whole_size() {
    for scope in [
        ekdys_peer::FILE_TRANSFER_SCOPE,
        ekdys_peer::COMPRESSIBLE_FILE_SCOPE,
    ] {
        verify_stream_resume(scope);
    }
}

fn verify_stream_resume(transfer_scope: &str) {
    use ekdys_peer::{Control, FileContent, FilePrefix, FileTransfers, Listener};
    use std::{io, num::NonZeroU64};
    struct Full;
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::StorageFull.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let pki = Pki::new();
    let mut data = vec![53; 512 * 1024 + 19];
    use ring::rand::{SecureRandom, SystemRandom};
    SystemRandom::new().fill(&mut data[384 * 1024..]).unwrap();
    let size = data.len() as u64;
    let reused = 7501;
    let content = FileContent::new(size, digest_of(&mut data.as_slice())).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let slots = FileTransfers::new(1, 1, NonZeroU64::new(size)).unwrap();
    let sender_slots = FileTransfers::new(1, 1, None).unwrap();
    let mut restored = data[..reused].to_vec();
    for full in [true, false] {
        let mut prefix = FilePrefix::default();
        prefix.extend(&restored).unwrap();
        let inbound = pki.pair(0, 1, transfer_scope);
        let outbound = pki.pair(1, 0, transfer_scope);
        if !full {
            slots.set_max_bytes(NonZeroU64::new(size - reused as u64));
            assert_eq!(
                slots
                    .admit(*inbound.peer_sha256(), content, end, &|| false, &|| Ok(()))
                    .err(),
                Some("file_transfer_too_large")
            );
            slots.set_max_bytes(NonZeroU64::new(size));
        }
        let listener = Listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            &Control::new(Instant::now(), &|| false),
        )
        .unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::scope(|scope| {
            let sending = scope.spawn(|| {
                let traffic = ekdys_peer::Traffic::default();
                let result = sender_slots
                    .admit(*outbound.peer_sha256(), content, end, &|| false, &|| Ok(()))
                    .unwrap()
                    .with_traffic(&traffic)
                    .send(outbound, addr, "peer.ekdys.test", &mut data.as_slice());
                (result, traffic.take_sample().uploaded)
            });
            let receipt = slots
                .admit(*inbound.peer_sha256(), content, end, &|| false, &|| Ok(()))
                .unwrap();
            if full {
                assert_eq!(
                    receipt.receive_from(&listener, inbound, &mut Full, prefix),
                    Err("peer_file_storage_full")
                );
                assert!(sending.join().unwrap().0.is_err());
            } else {
                receipt
                    .receive_from(&listener, inbound, &mut restored, prefix)
                    .unwrap();
                let (result, wire) = sending.join().unwrap();
                result.unwrap();
                if transfer_scope == ekdys_peer::COMPRESSIBLE_FILE_SCOPE {
                    assert!((128 * 1024..size / 2).contains(&wire));
                } else {
                    assert!(wire >= size - reused as u64);
                }
            }
        });
    }
    assert_eq!(restored, data);
}
