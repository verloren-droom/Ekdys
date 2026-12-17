//! Exercise both child processes from the selected desktop installation.
use super::{
    cli, hash,
    pki::{Pki, SCOPE},
    private_channel::{channel, finish},
    refused,
};
use ekdys_core::encoding::encode_hex;
use serde_json::Value;
use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    process::{Child, Output, Stdio},
};

struct Peer {
    child: Option<Child>,
    input: Box<dyn Write>,
    output: Box<dyn Read>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Peer {
    fn launch(command: &mut std::process::Command, file: Option<&Path>, receiving: bool) -> Self {
        command.stderr(Stdio::piped());
        let (input, output) = channel(command);
        #[cfg(unix)]
        if let Some(path) = file {
            command.stdout(
                std::fs::File::options()
                    .read(true)
                    .write(receiving)
                    .open(path)
                    .unwrap(),
            );
        }
        #[cfg(windows)]
        let _ = receiving;
        let call = Self {
            child: Some(command.spawn().unwrap()),
            input: Box::new(input),
            output: Box::new(output),
        };
        #[cfg(windows)]
        let mut call = call;
        #[cfg(windows)]
        if let Some(path) = file {
            let bytes = path.as_os_str().as_encoded_bytes();
            call.input
                .write_all(&(bytes.len() as u16).to_be_bytes())
                .unwrap();
            call.input.write_all(bytes).unwrap();
        }
        call
    }

    fn start(pki: &Pki, address: SocketAddrV4, payload: &[u8]) -> (Self, [u8; 32]) {
        let listen = address.port() == 0;
        let local = usize::from(listen);
        let peer = pki.pin(1 - local);
        let mut command = cli();
        let (operation, fixture, mode) = if listen {
            ("worker", "peer-async-ts", "listen")
        } else {
            ("plugin", "peer-ts", "connect")
        };
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/plugins")
            .join(fixture)
            .canonicalize()
            .unwrap();
        let package = ekdys_package::Package::read(&path).unwrap();
        command
            .args(["p2p", operation])
            .arg(path)
            .arg(mode)
            .arg(address.to_string());
        if !listen {
            command.arg("peer.ekdys.test");
        }
        command.args([&peer, &hash(&pki.crls), SCOPE]);
        let mut call = Self::launch(&mut command, None, false);
        drop(command);
        let key = pki.key(local);
        let fields = [
            pki.root.as_slice(),
            &pki.crls,
            pki.chain(local),
            &key,
            payload,
        ];
        for field in fields {
            call.input
                .write_all(&(field.len() as u32).to_be_bytes())
                .unwrap();
        }
        for field in fields {
            call.input.write_all(field).unwrap();
        }
        let description = call.frame(4, 4096);
        assert_eq!(description["plugin"], package.manifest().name);
        assert_eq!(description["packageSha256"], encode_hex(package.sha256()));
        assert_eq!(description["mode"], mode);
        assert_eq!(description["address"], address.to_string());
        assert_eq!(
            description["serverName"].as_str(),
            (!listen).then_some("peer.ekdys.test")
        );
        assert_eq!(description["peerSha256"], peer);
        assert_eq!(description["crlSha256"], hash(&pki.crls));
        assert_eq!(description["scope"], SCOPE);
        assert_eq!(description["bytes"], payload.len());
        assert_eq!(description["payloadSha256"], hash(payload));
        let mut challenge = [0; 32];
        call.output.read_exact(&mut challenge).unwrap();
        (call, challenge)
    }

    fn frame(&mut self, tag: u8, limit: usize) -> Value {
        let mut header = [0; 5];
        self.output.read_exact(&mut header).unwrap();
        assert_eq!(header[0], tag);
        let size = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        assert!((1..=limit).contains(&size));
        let mut bytes = vec![0; size];
        self.output.read_exact(&mut bytes).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn approve(&mut self, challenge: &[u8; 32]) -> SocketAddrV4 {
        self.input.write_all(challenge).unwrap();
        let mut ready = [0; 7];
        self.output.read_exact(&mut ready).unwrap();
        assert_eq!(ready[0], 2);
        assert_eq!(ready[1..5], Ipv4Addr::LOCALHOST.octets());
        let port = u16::from_be_bytes([ready[5], ready[6]]);
        assert_ne!(port, 0);
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)
    }

    fn close(mut self) -> Output {
        let result = finish(self.child.take().unwrap());
        match self.output.read(&mut [0]) {
            Ok(0) => {}
            // The worker observes cancellation without consuming the byte.
            // Closing a Unix socket with unread input can reset the peer.
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {
                assert!(!result.status.success());
                assert!(result.stderr.ends_with(b"worker_cancelled\n"));
            }
            other => panic!("unexpected peer channel termination: {other:?}"),
        }
        assert!(result.stdout.is_empty());
        result
    }
}

#[test]
fn selected_file_transfers_through_private_cli_channels_and_syncs_ciphertext() {
    use ekdys_core::encoding::parse_hex;
    use ekdys_private::{envelope::ConfidentialKey, stream::SealedReader};
    use std::fs::{self, File};
    use zeroize::Zeroizing;

    let pki = Pki::new();
    let target = pki.record_path("file-transfer");
    let source = target.with_file_name("source.bin");
    let body = vec![93; 256 * 1024 + 17];
    let digest = parse_hex::<32>(&hash(&body)).unwrap();
    fs::write(&source, &body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&target)
            .unwrap();
    }
    #[cfg(windows)]
    ekdys_private::files::PrivateSecurity::current_user()
        .unwrap()
        .create_publication_file(&target)
        .unwrap();
    let start = |address: SocketAddrV4, path: &Path| {
        let receiving = address.port() == 0;
        let local = usize::from(receiving);
        let pin = pki.pin(1 - local);
        let mode = if receiving { "receive" } else { "send" };
        let id = ekdys_private::files::file_identity(&File::open(path).unwrap()).unwrap();
        let mut command = cli();
        command.args(["p2p", "file", mode, &address.to_string()]);
        if !receiving {
            command.arg("peer.ekdys.test");
        }
        command.args([&pin, "--progress", "--compress"]);
        let mut call = Peer::launch(&mut command, Some(path), receiving);
        drop(command);
        let key = pki.key(local);
        let fields = [pki.root.as_slice(), &pki.crls, pki.chain(local), &key];
        for field in fields {
            call.input
                .write_all(&(field.len() as u32).to_be_bytes())
                .unwrap();
        }
        for field in fields {
            call.input.write_all(field).unwrap();
        }
        call.input
            .write_all(&parse_hex::<32>(&hash(&pki.crls)).unwrap())
            .unwrap();
        call.input
            .write_all(&(body.len() as u64).to_be_bytes())
            .unwrap();
        call.input.write_all(&digest).unwrap();
        call.input.write_all(&15u32.to_be_bytes()).unwrap();
        if receiving {
            call.input.write_all(&[7; 32]).unwrap();
        }
        let approval = call.frame(10, 4096);
        assert_eq!(approval["device"], id.0.to_string());
        assert_eq!(approval["inode"], id.1.to_string());
        assert_eq!(approval["mode"], mode);
        assert_eq!(approval["address"], address.to_string());
        assert_eq!(approval["peer"], pin);
        assert_eq!(approval["sha256"], encode_hex(&digest));
        assert_eq!(approval["bytes"], body.len().to_string());
        assert_eq!(approval["compression"], "lz4");
        assert_eq!(approval["progress"], true);
        let mut challenge = [0; 32];
        call.output.read_exact(&mut challenge).unwrap();
        let ready = call.approve(&challenge);
        (call, ready)
    };
    let (receiver, address) = start(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0), &target);
    let (sender, selected) = start(address, &source);
    assert_eq!(selected, address);
    for mut call in [sender, receiver] {
        let mut transferred = 0;
        loop {
            let mut header = [0; 5];
            call.output.read_exact(&mut header).unwrap();
            if header == [11, 0, 0, 0, 32] {
                break;
            }
            assert_eq!(header, [12, 0, 0, 0, 24]);
            let mut sample = [0; 24];
            call.output.read_exact(&mut sample).unwrap();
            transferred = u64::from_be_bytes(sample[16..].try_into().unwrap());
        }
        assert_eq!(transferred, body.len() as u64);
        let mut actual = [0; 32];
        call.output.read_exact(&mut actual).unwrap();
        assert_eq!(actual, digest);
        assert!(call.close().status.success());
    }
    let key = ConfidentialKey::new(Zeroizing::new([7; 32]));
    let mut result = Vec::new();
    SealedReader::new(
        File::open(target).unwrap(),
        &key,
        &digest,
        body.len() as u64,
    )
    .read_to_end(&mut result)
    .unwrap();
    assert_eq!(result, body);
}

#[test]
fn private_peer_approval_cancellation_and_async_resume_through_bundled_worker() {
    let pki = Pki::new();
    let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    refused(
        cli()
            .args([
                "p2p",
                "listen",
                &local.to_string(),
                &pki.pin(0),
                &hash(&pki.crls),
                SCOPE,
            ])
            .stdin(Stdio::null())
            .output()
            .unwrap(),
        "peer_channel_required",
    );
    let (mut denied, mut challenge) = Peer::start(&pki, local, b"denied");
    challenge[0] ^= 1;
    denied.input.write_all(&challenge).unwrap();
    let result = denied.close();
    assert!(!result.status.success());
    assert!(result.stderr.ends_with(b"peer_approval_rejected\n"));

    let (mut cancelled, challenge) = Peer::start(&pki, local, b"cancel");
    cancelled.approve(&challenge);
    cancelled.input.write_all(&[1]).unwrap();
    let result = cancelled.close();
    assert!(!result.status.success());
    assert!(result.stderr.ends_with(b"worker_cancelled\n"));

    let (mut listener, challenge) = Peer::start(&pki, local, b"fresh");
    let address = listener.approve(&challenge);
    let payload = (0..ekdys_cli::host::peers::MAX_PLUGIN_PEER_BYTES)
        .map(|i| i as u8)
        .collect::<Vec<_>>();
    let (mut client, challenge) = Peer::start(&pki, address, &payload);
    assert_eq!(client.approve(&challenge), address);
    assert_eq!(
        client.frame(5, ekdys_core::MAX_JSON_BYTES)["payloadHex"],
        encode_hex(b"fresh")
    );
    let reversed: Vec<_> = payload.into_iter().rev().collect();
    assert_eq!(
        listener.frame(5, ekdys_core::MAX_JSON_BYTES)["payloadHex"],
        encode_hex(&reversed)
    );
    for result in [client.close(), listener.close()] {
        assert!(result.status.success() && result.stderr.is_empty());
    }
}
