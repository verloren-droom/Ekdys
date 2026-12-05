//! Independently selected synthetic device signer across actual TLS rotations.
use super::*;
use ekdys_cli::peers::device::DeviceBinding;
use ekdys_core::encoding::{encode_hex, parse_hex};
use ring::signature::{Ed25519KeyPair, KeyPair};

fn signer() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[41; 32]).unwrap()
}
fn proof(signer: &Ed25519KeyPair, revision: u64, peer: &str) -> [u8; 64] {
    let mut message = b"Ekdys peer device certificate\0\x01".to_vec();
    message.extend_from_slice(signer.public_key().as_ref());
    message.extend_from_slice(&revision.to_be_bytes());
    message.extend_from_slice(&parse_hex::<32>(peer).unwrap());
    signer.sign(&message).as_ref().try_into().unwrap()
}
fn binding(signer: &Ed25519KeyPair, revision: u64, pki: &Pki) -> DeviceBinding {
    DeviceBinding::new(
        &encode_hex(signer.public_key().as_ref()),
        &revision.to_string(),
        &pki.pin(1),
        &proof(signer, revision, &pki.pin(1)),
    )
    .unwrap()
}
fn create_device(
    pki: &Pki,
    path: &Path,
    device: DeviceBinding,
    control: &Control<'_>,
) -> (PairingRecord, String) {
    let candidate = PairingRecord::prepare(
        path,
        PROFILE,
        key(),
        RecordMaterial {
            device: Some(device),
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
    .unwrap();
    let expected = candidate.details().record_sha256;
    (candidate.commit(&expected, control).unwrap(), expected)
}
fn update(
    record: PairingRecord,
    pki: &Pki,
    device: Option<DeviceBinding>,
    control: &Control<'_>,
) -> Result<PreparedRecord, &'static str> {
    record.prepare_update(
        RecordMaterial {
            device,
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
fn device_proof_binds_exact_key_revision_and_certificate_before_any_record_or_network() {
    let pki = Pki::new();
    let signer = signer();
    let peer = pki.pin(1);
    let public = encode_hex(signer.public_key().as_ref());
    let signed = proof(&signer, 7, &peer);
    for revision in ["0", "01", "+1", "18446744073709551616"] {
        assert_eq!(
            DeviceBinding::new(&public, revision, &peer, &signed).err(),
            Some("peer_device_reference_invalid")
        );
    }
    for key in ["0".repeat(64), "A".repeat(64)] {
        assert_eq!(
            DeviceBinding::new(&key, "7", &peer, &signed).err(),
            Some("peer_device_reference_invalid")
        );
    }
    let other = Ed25519KeyPair::from_seed_unchecked(&[43; 32]).unwrap();
    for (key, revision, certificate) in [
        (encode_hex(other.public_key().as_ref()), "7", peer.clone()),
        (public.clone(), "8", peer.clone()),
        (public.clone(), "7", pki.pin(2)),
    ] {
        assert_eq!(
            DeviceBinding::new(&key, revision, &certificate, &signed).err(),
            Some("peer_device_proof_invalid")
        );
    }
    let mut damaged = signed;
    damaged[0] ^= 1;
    assert_eq!(
        DeviceBinding::new(&public, "7", &peer, &damaged).err(),
        Some("peer_device_proof_invalid")
    );
    let maximum = DeviceBinding::new(
        &public,
        &u64::MAX.to_string(),
        &peer,
        &proof(&signer, u64::MAX, &peer),
    )
    .unwrap();
    assert_eq!(maximum.details().certificate_revision, u64::MAX.to_string());
    let path = pki.record_path("bad-device");
    let mut cli = Cli::record_command(
        &[
            OsStr::new("pair-device"),
            path.as_os_str(),
            OsStr::new(PROFILE),
            OsStr::new(&public),
            OsStr::new("7"),
            OsStr::new(&peer),
            OsStr::new(&hash(&pki.crls)),
            OsStr::new(SCOPE),
            OsStr::new("peer.ekdys.test"),
        ],
        &[&[7; 32], &damaged],
        local(0),
        false,
    );
    let output = cli.finish();
    assert!(!output.status.success());
    assert_eq!(output.stderr, b"peer_device_proof_invalid\n");
    assert!(output.stdout.is_empty());
    assert!(!path.exists());
}

#[test]
fn device_record_rejects_identity_downgrade_and_revision_rollback_then_rotates_same_device() {
    let pki = Pki::new();
    let next = Pki::new();
    let signer = signer();
    let other = Ed25519KeyPair::from_seed_unchecked(&[43; 32]).unwrap();
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let path = pki.record_path("device-rotation");
    let (record, expected) = create_device(&pki, &path, binding(&signer, 7, &pki), &control);
    let id = record.details(&control).unwrap().pairing_id;
    record.close().unwrap();
    let original = fs::read(&path).unwrap();
    for (device, error) in [
        (None, "peer_device_required"),
        (Some(binding(&other, 8, &next)), "peer_device_mismatch"),
        (Some(binding(&signer, 6, &next)), "peer_device_rollback"),
        (Some(binding(&signer, 7, &next)), "peer_device_rollback"),
    ] {
        let record = PairingRecord::open(&path, PROFILE, &expected, key(), &control).unwrap();
        assert_eq!(update(record, &next, device, &control).err(), Some(error));
        assert_eq!(fs::read(&path).unwrap(), original);
    }
    let record = PairingRecord::open(&path, PROFILE, &expected, key(), &control).unwrap();
    // Binding a new device initially also checks the material's exact leaf.
    let other_path = pki.record_path("certificate-mode");
    let (plain, plain_hash) = create(&pki, &other_path, &control);
    assert_eq!(
        update(plain, &pki, Some(binding(&signer, 8, &next)), &control).err(),
        Some("peer_device_certificate_mismatch")
    );
    let plain = PairingRecord::open(&other_path, PROFILE, &plain_hash, key(), &control).unwrap();
    let enrolled = update(plain, &pki, Some(binding(&signer, 7, &pki)), &control).unwrap();
    let enrolled_hash = enrolled.details().record_sha256;
    let enrolled = enrolled.commit(&enrolled_hash, &control).unwrap();
    assert_eq!(
        enrolled
            .details(&control)
            .unwrap()
            .device
            .unwrap()
            .public_key,
        encode_hex(signer.public_key().as_ref())
    );
    enrolled.close().unwrap();
    let candidate = update(record, &pki, Some(binding(&signer, 7, &pki)), &control).unwrap();
    let unchanged = candidate.details().record_sha256;
    let mut record = candidate.commit(&unchanged, &control).unwrap();
    let mut host = plugin_host();
    let input = plugin_request(&pki, 1, "listen", b"old selected call");
    let selection = record.select(Mode::Listen, local(0), &control).unwrap();
    let old = Pending::new(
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
    let candidate = update(record, &next, Some(binding(&signer, 8, &next)), &control).unwrap();
    let current = candidate.details().record_sha256;
    let record = candidate.commit(&current, &control).unwrap();
    assert_eq!(
        old.exchange(&host, |_| panic!(
            "old device certificate cannot touch network"
        ))
        .err(),
        Some("peer_pairing_changed")
    );
    assert_eq!(record.details(&control).unwrap().pairing_id, id);
    record.close().unwrap();
    assert_eq!(
        PairingRecord::open(&path, PROFILE, &expected, key(), &control).err(),
        Some("peer_pairing_hash_mismatch")
    );
    let record = PairingRecord::open(&path, PROFILE, &current, key(), &control).unwrap();
    let device = record.details(&control).unwrap().device.unwrap();
    assert_eq!(device.public_key, encode_hex(signer.public_key().as_ref()));
    assert_eq!(device.certificate_revision, "8");
    record.close().unwrap();
    let mut server = Cli::new(&next, 1, 0, local(0), true, b"new device certificate");
    let address = server.approve();
    let mut client = paired(&path, &current, address, false, b"same selected device");
    client.approve_plugin_device(
        &next,
        1,
        b"same selected device",
        Some(&binding(&signer, 8, &next).details()),
    );
    assert_eq!(
        client.receive_plugin()["payloadHex"],
        encode_hex(b"new device certificate")
    );
    assert_eq!(server.receive(), b"same selected device");
    for output in [client.finish(), server.finish()] {
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stdout.is_empty());
    }
    let record = PairingRecord::open(&path, PROFILE, &current, key(), &control).unwrap();
    let candidate = record.prepare_revocation(&control).unwrap();
    assert_eq!(
        candidate.details().device.unwrap().public_key,
        encode_hex(signer.public_key().as_ref())
    );
    let revoked = candidate.details().record_sha256;
    candidate
        .commit(&revoked, &control)
        .unwrap()
        .close()
        .unwrap();
    let record = PairingRecord::open(&path, PROFILE, &revoked, key(), &control).unwrap();
    assert_eq!(
        update(record, &next, Some(binding(&signer, 9, &next)), &control).err(),
        Some("peer_pairing_revoked")
    );
}

#[test]
fn authenticated_device_records_still_reject_bad_proofs_old_format_and_noncanonical_metadata() {
    use ekdys_private::envelope::ConfidentialKey;
    let pki = Pki::new();
    let signer = signer();
    let no = || false;
    let control = Control::new(Instant::now(), &no);
    let path = pki.record_path("device-authenticated-input");
    let (record, expected) = create_device(&pki, &path, binding(&signer, 1, &pki), &control);
    record.close().unwrap();
    let original = fs::read_to_string(&path).unwrap();
    let envelope: Vec<u8> = original
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| parse_hex::<1>(std::str::from_utf8(pair).unwrap()).unwrap()[0])
        .collect();
    let confidential = ConfidentialKey::new(Zeroizing::new([7; 32]));
    let profile = parse_hex::<32>(PROFILE).unwrap();
    let mut decoded = Zeroizing::new(vec![0; envelope.len() - 32]);
    let plaintext = Zeroizing::new(
        confidential
            .open_payload(
                b"Ekdys local peer pairing\0\x01",
                &profile,
                &envelope,
                &mut decoded,
            )
            .unwrap()
            .to_vec(),
    );
    for (offset, value, domain, error) in [
        (
            0,
            0,
            b"Ekdys local peer pairing\0\x00".as_slice(),
            "peer_pairing_integrity",
        ),
        (
            0,
            0,
            b"Ekdys local peer pairing\0\x01".as_slice(),
            "peer_pairing_invalid",
        ),
        (
            110,
            2,
            b"Ekdys local peer pairing\0\x01".as_slice(),
            "peer_pairing_invalid",
        ),
        (
            110,
            0,
            b"Ekdys local peer pairing\0\x01".as_slice(),
            "peer_pairing_invalid",
        ),
        (
            151,
            plaintext[151] ^ 1,
            b"Ekdys local peer pairing\0\x01".as_slice(),
            "peer_device_proof_invalid",
        ),
        (
            26,
            plaintext[26] ^ 1,
            b"Ekdys local peer pairing\0\x01".as_slice(),
            "peer_device_proof_invalid",
        ),
    ] {
        let mut selected = plaintext.clone();
        selected[offset] = value;
        let mut altered = vec![0; selected.len() + 48];
        confidential
            .seal_payload(domain, &profile, &mut selected, &mut altered)
            .unwrap();
        let text = encode_hex(&altered);
        fs::write(&path, &text).unwrap();
        let candidate = hash(text.as_bytes());
        assert_eq!(
            PairingRecord::open(&path, PROFILE, &candidate, key(), &control).err(),
            Some(error)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    fs::write(&path, &original).unwrap();
    let record = PairingRecord::open(&path, PROFILE, &expected, key(), &control).unwrap();
    assert_eq!(
        record
            .details(&control)
            .unwrap()
            .device
            .unwrap()
            .certificate_revision,
        "1"
    );
    record.close().unwrap();
}

#[test]
fn real_cli_signed_device_create_update_and_async_consumer_match_independent_identity() {
    let first = Pki::new();
    let next = Pki::new();
    let signer = signer();
    let public = encode_hex(signer.public_key().as_ref());
    let path = first.record_path("device-cli");
    let mut expected = String::new();
    let mut id = None;
    for (pki, revision) in [(&first, 1u64), (&next, 2)] {
        let pin = pki.pin(1);
        let crl = hash(&pki.crls);
        let revision_text = revision.to_string();
        let private = pki.key(0);
        let mut args = vec![
            OsStr::new(if revision == 1 {
                "pair-device"
            } else {
                "update-device"
            }),
            path.as_os_str(),
            OsStr::new(PROFILE),
        ];
        if revision > 1 {
            args.push(OsStr::new(&expected));
        }
        args.extend([
            OsStr::new(&public),
            OsStr::new(&revision_text),
            OsStr::new(&pin),
            OsStr::new(&crl),
            OsStr::new(SCOPE),
            OsStr::new("peer.ekdys.test"),
        ]);
        let mut header = Vec::new();
        for bytes in [&pki.root[..], &pki.crls, pki.chain(0), &private] {
            header.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        }
        let before = fs::read(&path).ok();
        let mut cli = Cli::record_command(
            &args,
            &[
                &[7; 32],
                &proof(&signer, revision, &pin),
                &header,
                &pki.root,
                &pki.crls,
                pki.chain(0),
                &private,
            ],
            local(0),
            false,
        );
        let proposal = cli.record_proposal();
        assert_eq!(proposal["device"]["publicKey"], public);
        assert_eq!(proposal["device"]["certificateRevision"], revision_text);
        assert_eq!(fs::read(&path).ok(), before);
        assert_eq!(cli.confirm_record(), proposal);
        let output = cli.finish();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stdout.is_empty());
        if let Some(id) = &id {
            assert_eq!(&proposal["pairingId"], id);
        } else {
            id = Some(proposal["pairingId"].clone());
        }
        expected = proposal["recordSha256"].as_str().unwrap().into();
    }
    for selected in [
        None,
        Some((public.as_str(), "1")),
        Some((
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "2",
        )),
    ] {
        let mut call = match selected {
            None => Cli::sdk_paired(&next, local(1), &path, &expected, "device-mismatch"),
            Some(device) => {
                Cli::sdk_device_paired(&next, local(1), &path, &expected, device, "device-mismatch")
            }
        };
        let mut header = [0; 5];
        call.channel.read_exact(&mut header).unwrap();
        assert_eq!(header[0], 8);
        let mut code = vec![0; u32::from_be_bytes(header[1..].try_into().unwrap()) as usize];
        call.channel.read_exact(&mut code).unwrap();
        assert_eq!(code, b"peer_exchange_unknown");
        let output = call.finish();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stdout.is_empty());
    }
    let mut server = Cli::new(&next, 1, 0, local(0), true, b"device SDK reply");
    let address = server.approve();
    let mut client =
        Cli::sdk_device_paired(&next, address, &path, &expected, (&public, "2"), "normal");
    assert_eq!(client.sdk_ready(), address);
    assert_eq!(client.receive(), b"device SDK reply");
    assert_eq!(server.receive(), b"paired async request");
    for output in [client.finish(), server.finish()] {
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
}
