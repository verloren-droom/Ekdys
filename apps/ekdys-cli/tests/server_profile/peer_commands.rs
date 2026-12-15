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
        command
            .args([&peer, &hash(&pki.crls), SCOPE])
            .stderr(Stdio::piped());
        let (input, output) = channel(&mut command);
        let mut call = Self {
            child: Some(command.spawn().unwrap()),
            input: Box::new(input),
            output: Box::new(output),
        };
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
        assert_eq!(description["plugin"], package.manifest().id);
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
