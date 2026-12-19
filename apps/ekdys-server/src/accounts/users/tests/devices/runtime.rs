//! Actual account-mode CLI, isolated VM and live directory across TLS boundaries.
use super::*;
use ekdys_peer::{Control, Listener, account::SCOPE};
use std::{
    io::{Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
};
struct Process(Option<Child>);
impl Drop for Process {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
#[ignore = "requires EKDYS_TEST_CLI and the same-directory worker built by the full-chain runner"]
fn account_cli_checks_live_revocation_through_isolated_continuation_and_recovers() {
    let cli =
        std::path::PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit test CLI"));
    assert!(cli.is_absolute() && cli.is_file());
    let package = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/plugins/peer-async-ts");
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "runtime-authority@example.test",
        &control,
    );
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let device = signer(41);
    let first = enroll(&mut owner, &mut session, &device, &control);
    let pki = pki::Pki::new();
    let run = |owner: &mut UserDirectory, generation: u64, allowed: bool| {
        let instance = owner.authority_instance().unwrap();
        let stop = AtomicBool::new(false);
        let cancelled = || stop.load(Ordering::Acquire);
        let network = Control::new(Instant::now(), &cancelled);
        let authority = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let peer = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let peer_address = peer.local_addr().unwrap();
        let mut message = b"Ekdys peer device certificate\0\x01".to_vec();
        message.extend_from_slice(device.public_key().as_ref());
        message.extend_from_slice(&1_u64.to_be_bytes());
        message.extend_from_slice(&parse_hex::<32>(&pki.pin(1)).unwrap());
        let proof = device.sign(&message);
        std::thread::scope(|threads| {
            let serving = threads.spawn(|| {
                let stopped = || false;
                let network = Control::new(Instant::now(), &stopped);
                for _ in 0..if allowed { 3 } else { 1 } {
                    owner
                        .serve_device_status(&authority, pki.pair(2, 0, SCOPE), &network, &control)
                        .unwrap();
                }
            });
            let remote = threads.spawn(|| {
                let cancelled = || stop.load(Ordering::Acquire);
                peer.exchange(
                    pki.pair(1, 0, pki::SCOPE),
                    b"remote reply",
                    &Control::new(Instant::now(), &cancelled),
                )
            });
            let (mut channel, input) = UnixStream::pair().unwrap();
            channel
                .set_read_timeout(Some(Duration::from_secs(8)))
                .unwrap();
            channel
                .set_write_timeout(Some(Duration::from_secs(8)))
                .unwrap();
            let mut process = Process(Some(
                Command::new(&cli)
                    .args(["p2p", "account-worker"])
                    .arg(&package)
                    .args([
                        &authority.local_addr().unwrap().to_string(),
                        "peer.ekdys.test",
                        &pki.pin(2),
                        &instance,
                        DEPLOYMENT,
                        &alice,
                        &generation.to_string(),
                        &public(&device),
                        "1",
                        "connect",
                        &peer_address.to_string(),
                        "peer.ekdys.test",
                        &pki.pin(1),
                        &pki::hash(&pki.crls),
                        pki::SCOPE,
                    ])
                    .stdin(Stdio::from(OwnedFd::from(input)))
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap(),
            ));
            channel.write_all(proof.as_ref()).unwrap();
            let fields = [
                &pki.root[..],
                &pki.crls,
                &pki.chain[0],
                &pki.keys[0],
                &b"synthetic request"[..],
            ];
            for bytes in fields {
                channel
                    .write_all(&(bytes.len() as u32).to_be_bytes())
                    .unwrap();
            }
            for bytes in fields {
                channel.write_all(bytes).unwrap();
            }
            let mut header = [0; 5];
            channel.read_exact(&mut header).unwrap();
            assert_eq!(header[0], 4);
            let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
            assert!(length <= 4096);
            let mut description = vec![0; length];
            channel.read_exact(&mut description).unwrap();
            let description: serde_json::Value = serde_json::from_slice(&description).unwrap();
            assert_eq!(description["device"]["publicKey"], public(&device));
            assert_eq!(description["peerSha256"], pki.pin(1));
            let mut challenge = [0; 32];
            channel.read_exact(&mut challenge).unwrap();
            channel.write_all(&challenge).unwrap();
            let mut ready = [0; 7];
            channel.read_exact(&mut ready).unwrap();
            assert_eq!(ready[0], 2);
            let mut result = Vec::new();
            channel.read_to_end(&mut result).unwrap();
            let output = process.0.take().unwrap().wait_with_output().unwrap();
            stop.store(true, Ordering::Release);
            serving.join().unwrap();
            let remote = remote.join().unwrap();
            assert!(output.stdout.is_empty());
            if allowed {
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(output.stderr.is_empty());
                assert_eq!(&*remote.unwrap(), b"synthetic request");
                assert_eq!(result[0], 5);
                let value: serde_json::Value = serde_json::from_slice(&result[5..]).unwrap();
                assert_eq!(value["payloadHex"], encode_hex(b"ylper etomer"));
            } else {
                assert!(!output.status.success());
                let diagnostic = output
                    .stderr
                    .strip_suffix(b"\npeer_account_revoked\n")
                    .expect("the final status must report revocation");
                assert!(diagnostic.len() + 1 < 1024 && !diagnostic.contains(&b'\n'));
                let failure = diagnostic.strip_prefix(b"worker_interaction ").unwrap();
                assert_eq!(
                    ekdys_core::parse_json(std::str::from_utf8(failure).unwrap()).unwrap(),
                    serde_json::json!({
                        "cause": {"stage":"host_exchange","code":"host_exchange_failed"},
                        "prior": null,
                        "worker": null,
                    })
                );
                assert!(result.is_empty());
                assert!(remote.is_err());
            }
        });
    };
    run(&mut owner, first, true);
    let prepared = owner
        .prepare_device_revocation(&mut session, first, &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    prepared.commit(&hash).unwrap();
    run(&mut owner, first, false);
    let next = enroll(&mut owner, &mut session, &device, &control);
    run(&mut owner, first, false);
    run(&mut owner, next, true);
}
