//! Real local material maintenance, original call invalidation and TLS recovery.
use super::*;

fn propose(
    record: PairingRecord,
    pki: &Pki,
    control: &Control<'_>,
) -> Result<PreparedRecord, &'static str> {
    record.prepare_update(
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
}

#[test]
fn pairing_update_cancels_old_tls_then_new_owner_uses_rotated_material_once() {
    let original_pki = Pki::new();
    let next = Pki::new();
    let path = original_pki.record_path("update-handshake");
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let (mut record, original) = create(&original_pki, &path, &control);
    let id = record.details(&control).unwrap().pairing_id;
    let listener = TcpListener::bind(local(0)).unwrap();
    let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else {
        unreachable!()
    };
    let selection = record.select(Mode::Connect, address, &control).unwrap();
    let input = plugin_request(&original_pki, 1, "connect", b"old call must stop");
    let mut record = std::thread::scope(|scope| {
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
        assert!(stream.read(&mut [0; 4096]).unwrap() > 0);
        let candidate = propose(record, &next, &control).unwrap();
        assert_eq!(candidate.details().pairing_id, id);
        assert_eq!(candidate.details().revision, 2);
        assert_eq!(candidate.details().peer_sha256, next.pin(1));
        assert_eq!(candidate.details().crl_sha256, hash(&next.crls));
        let expected = candidate.details().record_sha256;
        let start = Instant::now();
        let record = candidate.commit(&expected, &control).unwrap();
        assert_eq!(task.join().unwrap().err(), Some("peer_cancelled"));
        assert!(start.elapsed() < Duration::from_secs(1));
        let mut remaining = Vec::new();
        let ended = stream.take(65537).read_to_end(&mut remaining);
        assert!(ended.is_ok() || ended.unwrap_err().kind() == std::io::ErrorKind::ConnectionReset);
        assert!(remaining.len() <= 65536);
        record
    });
    drop(listener);
    let expected = record.details(&control).unwrap().record_sha256;
    assert_ne!(expected, original);
    let mut host = plugin_host();
    let input = plugin_request(&next, 1, "listen", b"new identity");
    let selection = record.select(Mode::Listen, local(0), &control).unwrap();
    let operation = Pending::new(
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
    let remote = next.pair(1, 0, SCOPE);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::scope(|scope| {
        let task = scope.spawn(move || {
            let no = || false;
            remote.connect(
                rx.recv_timeout(Duration::from_secs(2)).unwrap(),
                "peer.ekdys.test",
                b"rotated reply",
                &Control::new(Instant::now(), &no),
            )
        });
        let result = operation
            .exchange(&host, |address| {
                tx.send(address).unwrap();
                Ok(())
            })
            .unwrap();
        let result: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            result["payloadHex"],
            ekdys_core::encoding::encode_hex(b"rotated reply")
        );
        assert_eq!(&**task.join().unwrap().unwrap(), b"new identity");
    });
    assert_eq!(
        record.select(Mode::Listen, local(0), &control).err(),
        Some("peer_pairing_consumed")
    );
    record.close().unwrap();
    assert_eq!(
        PairingRecord::open(&path, PROFILE, &original, key(), &control).err(),
        Some("peer_pairing_hash_mismatch")
    );
    let record = PairingRecord::open(&path, PROFILE, &expected, key(), &control).unwrap();
    assert_eq!(record.details(&control).unwrap().pairing_id, id);
    let candidate = record.prepare_revocation(&control).unwrap();
    let revoked = candidate.details().record_sha256;
    let record = candidate.commit(&revoked, &control).unwrap();
    assert_eq!(record.details(&control).unwrap().revision, 3);
    assert_eq!(
        propose(record, &next, &control).err(),
        Some("peer_pairing_revoked")
    );
    assert_eq!(hash(&fs::read(&path).unwrap()), revoked);
}

#[test]
fn refused_pairing_updates_preserve_disk_and_never_revive_old_pending() {
    let pki = Pki::new();
    let mut next = Pki::new();
    let path = pki.record_path("update-refusals");
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let (record, expected) = create(&pki, &path, &control);
    record.close().unwrap();
    let original = fs::read(&path).unwrap();
    for outcome in ["abandon", "confirmation", "cancel", "source", "invalid"] {
        let mut record = PairingRecord::open(&path, PROFILE, &expected, key(), &control).unwrap();
        let mut host = plugin_host();
        let input = plugin_request(&pki, 1, "listen", b"cannot revive");
        let selection = record.select(Mode::Listen, local(0), &control).unwrap();
        let pending = Pending::new(
            &host,
            "dev.test.first",
            &input,
            selection,
            Instant::now(),
            &no,
        )
        .unwrap();
        if outcome == "invalid" {
            let saved = std::mem::replace(&mut next.crls, b"bad CRL".to_vec());
            assert_eq!(
                propose(record, &next, &control).err(),
                Some("peer_revocation_invalid")
            );
            next.crls = saved;
        } else {
            let proposed = propose(record, &next, &control).unwrap();
            let candidate = proposed.details().record_sha256;
            match outcome {
                "abandon" => drop(proposed),
                "confirmation" => assert_eq!(
                    proposed.commit(&expected, &control).err(),
                    Some("peer_pairing_confirmation")
                ),
                "cancel" => {
                    let yes = || true;
                    assert_eq!(
                        proposed
                            .commit(&candidate, &Control::new(Instant::now(), &yes))
                            .err(),
                        Some("peer_cancelled")
                    );
                }
                "source" => {
                    let moved = path.with_extension("saved");
                    fs::rename(&path, &moved).unwrap();
                    assert_eq!(
                        proposed.commit(&candidate, &control).err(),
                        Some("peer_pairing_unavailable")
                    );
                    fs::rename(moved, &path).unwrap();
                }
                _ => unreachable!(),
            }
        }
        assert_eq!(
            pending.decide(&mut host, Consent::Allow).err(),
            Some("peer_pairing_changed")
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
    let record = PairingRecord::open(&path, PROFILE, &expected, key(), &control).unwrap();
    let proposed = propose(record, &next, &control).unwrap();
    let candidate = proposed.details().record_sha256;
    proposed
        .commit(&candidate, &control)
        .unwrap()
        .close()
        .unwrap();
}

#[test]
fn real_cli_pairing_update_reopens_new_certificates_for_sync_and_async_consumers() {
    let old = Pki::new();
    let next = Pki::new();
    let path = old.record_path("cli-update");
    let expected = cli_pair(&old, &path, 0, 1);
    let original = fs::read(&path).unwrap();
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let record = PairingRecord::open(&path, PROFILE, &expected, key(), &control).unwrap();
    let id = record.details(&control).unwrap().pairing_id;
    record.close().unwrap();
    let pin = next.pin(1);
    let crl = hash(&next.crls);
    let private = next.key(0);
    let mut header = Vec::new();
    for bytes in [&next.root[..], &next.crls, next.chain(0), &private] {
        header.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    }
    let mut cli = Cli::record_command(
        &[
            OsStr::new("update"),
            path.as_os_str(),
            OsStr::new(PROFILE),
            OsStr::new(&expected),
            OsStr::new(&pin),
            OsStr::new(&crl),
            OsStr::new(SCOPE),
            OsStr::new("peer.ekdys.test"),
        ],
        &[
            &[7; 32],
            &header,
            &next.root,
            &next.crls,
            next.chain(0),
            &private,
        ],
        local(0),
        false,
    );
    let proposal = cli.record_proposal();
    assert_eq!(proposal["pairingId"], id);
    assert_eq!(proposal["revision"], 2);
    assert_eq!(proposal["peerSha256"], pin);
    assert_eq!(proposal["crlSha256"], crl);
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(cli.confirm_record(), proposal);
    let output = cli.finish();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    let current = proposal["recordSha256"].as_str().unwrap();
    for asynchronous in [false, true] {
        let mut server = Cli::new(&next, 1, 0, local(0), true, b"new certificate reply");
        let address = server.approve();
        let mut client = if asynchronous {
            Cli::sdk_paired(&next, address, &path, current, "normal")
        } else {
            paired(&path, current, address, false, b"paired async request")
        };
        if asynchronous {
            assert_eq!(client.sdk_ready(), address);
            assert_eq!(client.receive(), b"new certificate reply");
        } else {
            client.approve_plugin(&next, 1, b"paired async request");
            assert_eq!(
                client.receive_plugin()["payloadHex"],
                ekdys_core::encoding::encode_hex(b"new certificate reply")
            );
        }
        assert_eq!(server.receive(), b"paired async request");
        for output in [client.finish(), server.finish()] {
            assert!(output.status.success(), "{:?}", output.stderr);
            assert!(output.stdout.is_empty() && output.stderr.is_empty());
        }
    }
}

#[test]
fn pairing_crl_only_update_rejects_revoked_peer_and_new_selected_peer_recovers() {
    let mut pki = Pki::new();
    let path = pki.record_path("update-crl");
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let (mut record, _) = create(&pki, &path, &control);
    let original_crl = hash(&pki.crls);
    pki.crls = pki.issue_crl("root", Some("1.pem"), false);
    assert_ne!(hash(&pki.crls), original_crl);
    for peer in [1, 2] {
        // First change only the CRL; then keep that signed list and explicitly
        // select another non-revoked peer. Recovery must not un-revoke peer 1.
        let candidate = record
            .prepare_update(
                RecordMaterial {
                    device: None,
                    peer_sha256: &pki.pin(peer),
                    crl_sha256: &hash(&pki.crls),
                    scope: SCOPE,
                    server_name: "peer.ekdys.test",
                    roots: &pki.root,
                    crls: &pki.crls,
                    chain: pki.chain(0),
                    private_key: pki.key(0),
                },
                &control,
            )
            .unwrap();
        let expected = candidate.details().record_sha256;
        record = candidate.commit(&expected, &control).unwrap();
        assert_eq!(record.details(&control).unwrap().revision, peer as u64 + 1);
        let mut host = plugin_host();
        let input = plugin_request(&pki, peer, "listen", b"approved after update");
        let selection = record.select(Mode::Listen, local(0), &control).unwrap();
        let call = Pending::new(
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
        let remote = pki.pair(peer, 0, SCOPE);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::scope(|scope| {
            let task = scope.spawn(move || {
                let no = || false;
                remote.connect(
                    rx.recv_timeout(Duration::from_secs(2)).unwrap(),
                    "peer.ekdys.test",
                    b"allowed replacement",
                    &Control::new(Instant::now(), &no),
                )
            });
            let result = call.exchange(&host, |address| {
                tx.send(address).unwrap();
                Ok(())
            });
            let remote = task.join().unwrap();
            if peer == 1 {
                assert_eq!(result.err(), Some("peer_tls_rejected"));
                assert!(remote.is_err());
            } else {
                assert!(result.is_ok());
                assert_eq!(&**remote.unwrap(), b"approved after update");
            }
        });
    }
    record.close().unwrap();
}
