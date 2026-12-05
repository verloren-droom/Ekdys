use super::*;
use ekdys_cli::{
    host::peers::record::{PairingRecord, PreparedRecord, RECORD_CHARS, RecordKey, RecordMaterial},
    host::peers::{Mode, Pending},
};
use ekdys_core::Consent;
use std::{ffi::OsStr, fs, os::unix::fs::PermissionsExt, path::Path};
use zeroize::Zeroizing;
#[path = "record/device.rs"]
mod device;
#[path = "record/update.rs"]
mod update;
const PROFILE: &str = "1111111111111111111111111111111111111111111111111111111111111111";
fn key() -> RecordKey {
    RecordKey::new(Zeroizing::new([7; 32])).unwrap()
}
fn prepare(pki: &Pki, path: &Path, control: &Control<'_>) -> PreparedRecord {
    PairingRecord::prepare(
        path,
        PROFILE,
        key(),
        RecordMaterial {
            device: None,
            peer_sha256: &pki.pin(1),
            crl_sha256: &hash(&pki.crls),
            scope: SCOPE,
            server_name: "peer.ekdys.test",
            roots: &pki.root,
            crls: &pki.crls,
            chain: pki.chain(0),
            private_key: pki.key(0),
        },
        control,
    )
    .unwrap()
}

#[test]
fn async_sdk_reopens_encrypted_pairing_then_tombstone_refuses_without_listening() {
    let pki = Pki::new();
    let path = pki.record_path("async-sdk");
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let (record, expected) = create(&pki, &path, &control);
    record.close().unwrap();
    let mut server = Cli::new(&pki, 1, 0, local(0), true, b"paired async reply");
    let address = server.approve();
    let mut client = Cli::sdk_paired(&pki, address, &path, &expected, "normal");
    assert_eq!(client.sdk_ready(), address);
    assert_eq!(client.receive(), b"paired async reply");
    assert_eq!(server.receive(), b"paired async request");
    for output in [client.finish(), server.finish()] {
        assert!(
            output.status.success(),
            "synthetic SDK controller: {:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
    let record = PairingRecord::open(&path, PROFILE, &expected, key(), &control).unwrap();
    let proposed = record.prepare_revocation(&control).unwrap();
    let hash = proposed.details().record_sha256;
    let revoked = proposed.commit(&hash, &control).unwrap();
    revoked.close().unwrap();
    let mut refused = Cli::sdk_paired(&pki, address, &path, &hash, "revoked");
    let mut header = [0; 5];
    refused.channel.read_exact(&mut header).unwrap();
    assert_eq!(header[0], 8);
    assert_eq!(u32::from_be_bytes(header[1..].try_into().unwrap()), 20);
    let mut code = [0; 20];
    refused.channel.read_exact(&mut code).unwrap();
    assert_eq!(&code, b"peer_pairing_revoked");
    let output = refused.finish();
    assert!(
        output.status.success(),
        "synthetic SDK controller: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn invalid_pairing_endpoint_preserves_original_selection_and_approved_exchange_recovers() {
    let pki = Pki::new();
    let path = pki.record_path("invalid-endpoint");
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let (mut record, expected) = create(&pki, &path, &control);
    let original = fs::read(&path).unwrap();
    for mode in [Mode::Connect, Mode::Listen] {
        let mut addresses = vec![
            std::net::SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 1),
            std::net::SocketAddrV4::new(Ipv4Addr::BROADCAST, 1),
            std::net::SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 1), 1),
        ];
        if mode == Mode::Connect {
            addresses.push(local(0));
        }
        for address in addresses {
            assert_eq!(
                record.select(mode, address, &control).err(),
                Some("peer_address_invalid")
            );
            assert_eq!(record.details(&control).unwrap().record_sha256, expected);
            assert_eq!(fs::read(&path).unwrap(), original);
        }
    }
    let selection = record.select(Mode::Listen, local(0), &control).unwrap();
    assert_eq!(
        record.select(Mode::Listen, local(0), &control).err(),
        Some("peer_pairing_consumed")
    );
    let input = plugin_request(&pki, 1, "listen", b"after rejected endpoint");
    let mut host = plugin_host();
    let approved = Pending::new(
        &host,
        "dev.test.first",
        &input,
        selection,
        Instant::now(),
        &no,
    )
    .unwrap()
    .decide(&mut host, Consent::Allow)
    .unwrap();
    let remote_pairing = pki.pair(1, 0, SCOPE);
    let (address_tx, address_rx) = std::sync::mpsc::sync_channel(1);
    let mut bound = None;
    std::thread::scope(|scope| {
        let remote = scope.spawn(move || {
            let no = || false;
            let control = Control::new(Instant::now(), &no);
            let address = address_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            remote_pairing.connect(address, "peer.ekdys.test", b"valid reply", &control)
        });
        let result = approved
            .exchange(&host, |address| {
                bound = Some(address);
                address_tx.send(address).unwrap();
                Ok(())
            })
            .unwrap();
        let result: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            result["payloadHex"],
            ekdys_core::encoding::encode_hex(b"valid reply")
        );
        assert_eq!(
            &**remote.join().unwrap().unwrap(),
            b"after rejected endpoint"
        );
    });
    assert_eq!(fs::read(&path).unwrap(), original);
    record.close().unwrap();
    assert!(bound.is_some());
}

#[test]
fn pairing_revocation_during_tls_handshake_cancels_and_fresh_pairing_recovers() {
    let pki = Pki::new();
    let path = pki.record_path("revoke-handshake");
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let (mut record, expected) = create(&pki, &path, &control);
    let listener = TcpListener::bind(local(0)).unwrap();
    let address = match listener.local_addr().unwrap() {
        std::net::SocketAddr::V4(a) => a,
        _ => unreachable!(),
    };
    let selection = record.select(Mode::Connect, address, &control).unwrap();
    let input = plugin_request(&pki, 1, "connect", b"never released before authentication");
    std::thread::scope(|scope| {
        let task = scope.spawn(move || {
            let no = || false;
            let mut host = plugin_host();
            Pending::new(
                &host,
                "dev.test.first",
                &input,
                selection,
                Instant::now(),
                &no,
            )
            .unwrap()
            .decide(&mut host, Consent::Allow)
            .unwrap()
            .exchange(&host, |_| Ok(()))
        });
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut hello = [0; 4096];
        assert!(stream.read(&mut hello).unwrap() > 0);
        // A real ClientHello has arrived, but this peer never authenticates.
        // Revoke the original record while its selected call waits on TLS.
        let proposed = record.prepare_revocation(&control).unwrap();
        let revoked = proposed.details().record_sha256;
        let started = Instant::now();
        let record = proposed.commit(&revoked, &control).unwrap();
        assert_eq!(task.join().unwrap().err(), Some("peer_cancelled"));
        assert!(started.elapsed() < Duration::from_secs(1));
        // Observe the actual selected TCP connection ending. Rebinding this
        // raw fixture's port would test TCP TIME_WAIT, rather than cleanup of
        // the production connecting endpoint.
        let mut remaining = Vec::new();
        let closed = stream.take(65537).read_to_end(&mut remaining);
        assert!(
            closed.is_ok() || closed.unwrap_err().kind() == std::io::ErrorKind::ConnectionReset
        );
        assert!(remaining.len() <= 65536);
        record.close().unwrap();
        assert!(PairingRecord::open(&path, PROFILE, &expected, key(), &control).is_err());
        let mut reopened = PairingRecord::open(&path, PROFILE, &revoked, key(), &control).unwrap();
        assert_eq!(
            reopened.select(Mode::Listen, local(0), &control).err(),
            Some("peer_pairing_revoked")
        );
        reopened.close().unwrap();
    });
    drop(listener);
    let fresh = pki.record_path("after-handshake-revoke");
    let (mut record, _) = create(&pki, &fresh, &control);
    assert!(record.select(Mode::Listen, local(0), &control).is_ok());
    record.close().unwrap();
    let (client, server) = exchange(&pki, b"fresh approval", b"new valid peer");
    assert!(client.is_ok() && server.is_ok());
}
fn create(pki: &Pki, path: &Path, control: &Control<'_>) -> (PairingRecord, String) {
    let proposed = prepare(pki, path, control);
    let hash = proposed.details().record_sha256;
    (proposed.commit(&hash, control).unwrap(), hash)
}
#[test]
fn encrypted_pairing_reopens_revokes_old_approval_and_requires_new_explicit_pairing() {
    let pki = Pki::new();
    let path = pki.record_path("record");
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let proposed = prepare(&pki, &path, &control);
    assert!(!path.exists());
    assert_eq!(
        proposed
            .commit(&"0".repeat(64), &control)
            .err()
            .map(|_| "rejected"),
        Some("rejected")
    );
    assert!(!path.exists());
    let (mut record, original) = create(&pki, &path, &control);
    let ciphertext = fs::read_to_string(&path).unwrap();
    assert_eq!(ciphertext.len(), RECORD_CHARS);
    assert!(
        ciphertext
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    assert_eq!(
        PairingRecord::open(&path, PROFILE, &original, key(), &control)
            .err()
            .map(|_| "busy"),
        Some("busy")
    );
    let mut host = plugin_host();
    let input = plugin_request(&pki, 1, "connect", b"never release after revoke");
    let selection = record.select(Mode::Connect, local(1), &control).unwrap();
    let approved = Pending::new(
        &host,
        "dev.test.first",
        &input,
        selection,
        Instant::now(),
        &no,
    )
    .unwrap()
    .decide(&mut host, Consent::Allow)
    .unwrap();
    let old_id = record.details(&control).unwrap().pairing_id;
    let proposed = record.prepare_revocation(&control).unwrap();
    let revoked = proposed.details().record_sha256;
    assert_ne!(original, revoked);
    assert_eq!(fs::read_to_string(&path).unwrap(), ciphertext);
    let record = proposed.commit(&revoked, &control).unwrap();
    assert_eq!(record.details(&control).unwrap().pairing_id, old_id);
    assert_eq!(record.details(&control).unwrap().revision, 2);
    assert_eq!(
        approved
            .exchange(&host, |_| panic!("revoked approval cannot touch network"))
            .err(),
        Some("peer_pairing_changed")
    );
    record.close().unwrap();
    assert_eq!(
        PairingRecord::open(&path, PROFILE, &original, key(), &control)
            .err()
            .map(|_| "stale"),
        Some("stale")
    );
    let mut record = PairingRecord::open(&path, PROFILE, &revoked, key(), &control).unwrap();
    assert_eq!(
        record
            .select(Mode::Listen, local(0), &control)
            .err()
            .map(|_| "revoked"),
        Some("revoked")
    );
    assert_eq!(
        record.prepare_revocation(&control).err().map(|_| "revoked"),
        Some("revoked")
    );
    assert_eq!(
        PairingRecord::prepare(
            &path,
            PROFILE,
            key(),
            RecordMaterial {
                device: None,
                peer_sha256: &pki.pin(1),
                crl_sha256: &hash(&pki.crls),
                scope: SCOPE,
                server_name: "peer.ekdys.test",
                roots: &pki.root,
                crls: &pki.crls,
                chain: pki.chain(0),
                private_key: pki.key(0)
            },
            &control
        )
        .err()
        .map(|_| "exists"),
        Some("exists")
    );
    let fresh = pki.record_path("fresh");
    let (mut record, _) = create(&pki, &fresh, &control);
    assert_ne!(record.details(&control).unwrap().pairing_id, old_id);
    let pending = Pending::new(
        &host,
        "dev.test.first",
        &input,
        record.select(Mode::Connect, local(1), &control).unwrap(),
        Instant::now(),
        &no,
    )
    .unwrap();
    record.close().unwrap();
    assert_eq!(
        pending.details(&host).err().map(|_| "closed"),
        Some("closed")
    );
}
#[test]
fn pairing_refusals_preserve_ciphertext_and_source_replacement_never_revives_pending() {
    let pki = Pki::new();
    let path = pki.record_path("refusals");
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let (record, expected) = create(&pki, &path, &control);
    record.close().unwrap();
    let original = fs::read(&path).unwrap();
    for (profile, hash, root) in [
        (PROFILE, expected.as_str(), [8; 32]),
        (&"2".repeat(64), expected.as_str(), [7; 32]),
        (PROFILE, &"0".repeat(64), [7; 32]),
    ] {
        assert!(
            PairingRecord::open(
                &path,
                profile,
                hash,
                RecordKey::new(Zeroizing::new(root)).unwrap(),
                &control
            )
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), original);
    }
    let mut damaged = original.clone();
    damaged[100] = if damaged[100] == b'0' { b'1' } else { b'0' };
    fs::write(&path, &damaged).unwrap();
    let damaged_hash = hash(&damaged);
    assert_eq!(
        PairingRecord::open(&path, PROFILE, &damaged_hash, key(), &control)
            .err()
            .map(|_| "integrity"),
        Some("integrity")
    );
    assert_eq!(fs::read(&path).unwrap(), damaged);
    fs::write(&path, &original).unwrap();
    let alias = path.with_extension("link");
    fs::hard_link(&path, &alias).unwrap();
    assert!(PairingRecord::open(&path, PROFILE, &expected, key(), &control).is_err());
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    assert!(PairingRecord::open(&alias, PROFILE, &expected, key(), &control).is_err());
    fs::remove_file(&alias).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(PairingRecord::open(&path, PROFILE, &expected, key(), &control).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let mut record = PairingRecord::open(&path, PROFILE, &expected, key(), &control).unwrap();
    let host = plugin_host();
    let input = plugin_request(&pki, 1, "listen", b"original");
    let pending = Pending::new(
        &host,
        "dev.test.first",
        &input,
        record.select(Mode::Listen, local(0), &control).unwrap(),
        Instant::now(),
        &no,
    )
    .unwrap();
    let moved = path.with_extension("saved");
    fs::rename(&path, &moved).unwrap();
    assert!(pending.details(&host).is_err());
    fs::rename(&moved, &path).unwrap();
    assert!(
        pending.details(&host).is_err(),
        "restoring source cannot revive an invalidated scope"
    );
    record.close().unwrap();
    PairingRecord::open(&path, PROFILE, &expected, key(), &control)
        .unwrap()
        .close()
        .unwrap();
    let cancelled = pki.record_path("cancelled");
    let stop = || {
        fs::read_dir(cancelled.parent().unwrap())
            .unwrap()
            .next()
            .is_some()
    };
    let stopped = Control::new(Instant::now(), &stop);
    let candidate = prepare(&pki, &cancelled, &stopped);
    let expected = candidate.details().record_sha256;
    assert!(candidate.commit(&expected, &stopped).is_err());
    assert!(!cancelled.exists());
    assert_eq!(
        fs::read_dir(cancelled.parent().unwrap()).unwrap().count(),
        0
    );
    create(&pki, &cancelled, &control).0.close().unwrap();
}
fn cli_pair(pki: &Pki, path: &Path, local_id: usize, remote: usize) -> String {
    let pin = pki.pin(remote);
    let crl = hash(&pki.crls);
    let root = [7; 32];
    let mut header = Vec::new();
    let private = pki.key(local_id);
    for b in [&pki.root[..], &pki.crls, pki.chain(local_id), &private] {
        header.extend_from_slice(&(b.len() as u32).to_be_bytes());
    }
    let mut cli = Cli::record_command(
        &[
            OsStr::new("pair"),
            path.as_os_str(),
            OsStr::new(PROFILE),
            OsStr::new(&pin),
            OsStr::new(&crl),
            OsStr::new(SCOPE),
            OsStr::new("peer.ekdys.test"),
        ],
        &[
            &root,
            &header,
            &pki.root,
            &pki.crls,
            pki.chain(local_id),
            &private,
        ],
        local(0),
        false,
    );
    let proposal = cli.record_proposal();
    assert!(!path.exists());
    let result = cli.confirm_record();
    assert_eq!(proposal, result);
    assert_eq!(result["status"], "active");
    let output = cli.finish();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stdout.is_empty());
    result["recordSha256"].as_str().unwrap().into()
}

fn paired(
    path: &Path,
    expected: &str,
    address: std::net::SocketAddrV4,
    listening: bool,
    body: &[u8],
) -> Cli {
    let package = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/plugins/peer-ts");
    Cli::record_command(
        &[
            OsStr::new("paired"),
            package.as_os_str(),
            OsStr::new(if listening { "listen" } else { "connect" }),
            OsStr::new(&address.to_string()),
            path.as_os_str(),
            OsStr::new(PROFILE),
            OsStr::new(expected),
        ],
        &[&[7; 32], &(body.len() as u32).to_be_bytes(), body],
        address,
        listening,
    )
}
#[test]
fn real_cli_encrypted_pairing_plugin_exchange_revoke_and_new_pairing_recover() {
    let pki = Pki::new();
    let first = pki.record_path("first-cli");
    let second = pki.record_path("second-cli");
    let a = cli_pair(&pki, &first, 0, 1);
    let b = cli_pair(&pki, &second, 1, 0);
    let exchange = |a_path: &Path, a_hash: &str| {
        let mut server = paired(&second, &b, local(0), true, b"paired reply");
        let address = server.approve_plugin(&pki, 0, b"paired reply");
        let mut client = paired(a_path, a_hash, address, false, b"paired request");
        client.approve_plugin(&pki, 1, b"paired request");
        assert_eq!(
            client.receive_plugin()["payloadHex"],
            ekdys_core::encoding::encode_hex(b"paired reply")
        );
        assert_eq!(
            server.receive_plugin()["payloadHex"],
            ekdys_core::encoding::encode_hex(b"paired request")
        );
        for output in [client.finish(), server.finish()] {
            assert!(output.status.success(), "{:?}", output.stderr);
            assert!(output.stdout.is_empty());
        }
    };
    exchange(&first, &a);
    let mut cli = Cli::record_command(
        &[
            OsStr::new("revoke"),
            first.as_os_str(),
            OsStr::new(PROFILE),
            OsStr::new(&a),
        ],
        &[&[7; 32]],
        local(0),
        false,
    );
    let proposal = cli.record_proposal();
    assert_eq!(proposal["status"], "revoked");
    let result = cli.confirm_record();
    assert_eq!(proposal, result);
    assert!(cli.finish().status.success());
    let revoked = result["recordSha256"].as_str().unwrap();
    for expected in [&a, revoked] {
        let output = paired(&first, expected, local(0), true, b"never bind").finish();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(
            output.stderr,
            if expected == revoked {
                b"peer_pairing_revoked\n".as_slice()
            } else {
                b"peer_pairing_hash_mismatch\n".as_slice()
            }
        );
    }
    let fresh = pki.record_path("fresh-cli");
    let fresh_hash = cli_pair(&pki, &fresh, 0, 1);
    exchange(&fresh, &fresh_hash);
}

#[test]
fn closing_pairing_at_network_boundary_cancels_before_any_connection_and_fresh_open_recovers() {
    let pki = Pki::new();
    let path = pki.record_path("boundary");
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let (mut record, expected) = create(&pki, &path, &control);
    let listener = TcpListener::bind(local(0)).unwrap();
    let address = match listener.local_addr().unwrap() {
        std::net::SocketAddr::V4(a) => a,
        _ => unreachable!(),
    };
    listener.set_nonblocking(true).unwrap();
    let mut host = plugin_host();
    let input = plugin_request(&pki, 1, "connect", b"not sent");
    let approved = Pending::new(
        &host,
        "dev.test.first",
        &input,
        record.select(Mode::Connect, address, &control).unwrap(),
        Instant::now(),
        &no,
    )
    .unwrap()
    .decide(&mut host, Consent::Allow)
    .unwrap();
    assert_eq!(
        approved.exchange(&host, |_| record.close()).err(),
        Some("peer_cancelled")
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    // Keep the observing port reserved while reopening. Rebinding after drop
    // races the other parallel journeys' ephemeral-port allocations.
    let mut reopened = PairingRecord::open(&path, PROFILE, &expected, key(), &control).unwrap();
    assert!(reopened.select(Mode::Connect, address, &control).is_ok());
    reopened.close().unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
