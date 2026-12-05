//! Real authenticated records; no transport or database compression is enabled.
use super::*;

fn write_with_compression(
    store: &mut RecordStore,
    host: &Host,
    owner: &mut KeyOwner,
    plaintext: &[u8],
    compression: Compression,
) -> u64 {
    let pending = store
        .begin_write(host, owner, plaintext, compression)
        .unwrap();
    store.commit_write(host, owner, pending).unwrap()
}

fn synthetic_json() -> Vec<u8> {
    let item = r#"{"kind":"draft","text":"synthetic repeating record content","pending":false}"#;
    format!("{{\"items\":[{}]}}", vec![item; 256].join(",")).into_bytes()
}

fn incompressible_bytes() -> Vec<u8> {
    // Fixed synthetic data makes the raw fallback independent of the OS RNG.
    let mut state = 0x4c32_b107_92ad_73f5_u64;
    (0..MAX_PLAINTEXT_BYTES)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

#[test]
fn records_round_trip_json_binary_and_exact_boundaries_under_both_policies() {
    let (host, mut owner, mut store) = setup();
    let cases = [
        (synthetic_json(), true),
        ((0..=u8::MAX).cycle().take(16_384).collect(), true),
        (incompressible_bytes(), false),
        (Vec::new(), false),
        (vec![0x85], false),
        (vec![b'a'; MAX_PLAINTEXT_BYTES], true),
    ];
    let mut revision = 0;
    for compression in [Compression::Disabled, Compression::IfSmaller] {
        for (plaintext, compressible) in &cases {
            revision += 1;
            assert_eq!(
                write_with_compression(&mut store, &host, &mut owner, plaintext, compression),
                revision
            );
            read(&store, &host, &owner, plaintext);
            let encoded = owner
                .key
                .open(&store.associated_data, current(&store))
                .unwrap();
            let compressed = matches!(compression, Compression::IfSmaller) && *compressible;
            assert_eq!(encoded[0], 1);
            assert_eq!(encoded[1], u8::from(compressed));
            assert_eq!(
                u32::from_be_bytes(encoded[2..6].try_into().unwrap()) as usize,
                plaintext.len()
            );
            assert!(
                current(&store).ciphertext.len()
                    <= plaintext.len() + crate::ENCODED_HEADER_BYTES + 16
            );
            if compressed {
                assert!(encoded.len() < plaintext.len() + crate::ENCODED_HEADER_BYTES);
            } else {
                assert_eq!(&encoded[crate::ENCODED_HEADER_BYTES..], plaintext);
            }
        }
    }
}

#[test]
fn rejected_input_or_authority_does_not_consume_a_compression_write_nonce() {
    let (mut host, mut owner, mut store) = setup();
    let original = synthetic_json();
    assert_eq!(
        write_with_compression(
            &mut store,
            &host,
            &mut owner,
            &original,
            Compression::IfSmaller
        ),
        1
    );
    let committed = copy_record(current(&store));
    let oversized = vec![b'a'; MAX_PLAINTEXT_BYTES + 1];
    for compression in [Compression::Disabled, Compression::IfSmaller] {
        rejected(
            store.begin_write(&host, &mut owner, &oversized, compression),
            ProtectionError::InvalidInput,
        );
    }
    host.decide(
        PLUGIN,
        Capability::RecordWrite,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    for compression in [Compression::Disabled, Compression::IfSmaller] {
        rejected(
            store.begin_write(&host, &mut owner, &original, compression),
            ProtectionError::Authorization(HostError::Disabled),
        );
    }
    owner.lock();
    rejected(
        store.begin_write(&host, &mut owner, &original, Compression::IfSmaller),
        ProtectionError::Locked,
    );
    assert_eq!(store.revision(), 1);
    assert_eq!(current(&store).nonce, committed.nonce);
    assert_eq!(current(&store).ciphertext, committed.ciphertext);

    owner.unlock().unwrap();
    authorize(&mut host);
    read(&store, &host, &owner, &original);
    assert_eq!(
        write_with_compression(
            &mut store,
            &host,
            &mut owner,
            &original,
            Compression::IfSmaller
        ),
        2
    );
    assert_eq!(
        u64::from_be_bytes(current(&store).nonce[4..].try_into().unwrap()),
        1
    );
    read(&store, &host, &owner, &original);
}

#[test]
fn compressed_pending_results_obey_locks_revocation_and_revision_conflicts() {
    for change in ["host_lock", "owner_lock", "revoke", "conflict"] {
        let (mut host, mut owner, mut store) = setup();
        let original = synthetic_json();
        let candidate = vec![b'x'; MAX_PLAINTEXT_BYTES];
        assert_eq!(
            write_with_compression(
                &mut store,
                &host,
                &mut owner,
                &original,
                Compression::IfSmaller
            ),
            1
        );
        let pending_read = store.begin_read(&host, &owner).unwrap();
        let pending_write = store
            .begin_write(&host, &mut owner, &candidate, Compression::IfSmaller)
            .unwrap();
        let retained_read = store.begin_read(&host, &owner).unwrap();
        let retained_write = store
            .begin_write(&host, &mut owner, &candidate, Compression::IfSmaller)
            .unwrap();
        let revision = if change == "conflict" {
            write_with_compression(
                &mut store,
                &host,
                &mut owner,
                &original,
                Compression::IfSmaller,
            )
        } else {
            1
        };
        let committed = copy_record(current(&store));
        let (before_recovery, after_recovery) = match change {
            "host_lock" => {
                host.lock_authorization();
                (
                    ProtectionError::Authorization(HostError::AuthorizationLocked),
                    ProtectionError::Authorization(HostError::StaleTicket),
                )
            }
            "owner_lock" => {
                owner.lock();
                (ProtectionError::Locked, ProtectionError::StaleOperation)
            }
            "revoke" => {
                host.decide(
                    PLUGIN,
                    Capability::RecordWrite,
                    Consent::Deny,
                    Duration::ZERO,
                )
                .unwrap();
                let stale = ProtectionError::Authorization(HostError::StaleTicket);
                (stale, stale)
            }
            "conflict" => (
                ProtectionError::RevisionConflict,
                ProtectionError::RevisionConflict,
            ),
            _ => unreachable!(),
        };
        rejected(
            store.finish_read(&host, &owner, pending_read),
            before_recovery,
        );
        rejected(
            store.commit_write(&host, &owner, pending_write),
            before_recovery,
        );
        match change {
            "host_lock" => {
                host.unlock_authorization().unwrap();
                rejected(
                    store.begin_read(&host, &owner),
                    ProtectionError::Authorization(HostError::Disabled),
                );
                authorize(&mut host);
            }
            "owner_lock" => owner.unlock().unwrap(),
            "revoke" => authorize(&mut host),
            "conflict" => {}
            _ => unreachable!(),
        }
        rejected(
            store.finish_read(&host, &owner, retained_read),
            after_recovery,
        );
        rejected(
            store.commit_write(&host, &owner, retained_write),
            after_recovery,
        );
        assert_eq!(store.revision(), revision);
        assert_eq!(current(&store).nonce, committed.nonce);
        assert_eq!(current(&store).ciphertext, committed.ciphertext);
        read(&store, &host, &owner, &original);
        assert_eq!(
            write_with_compression(
                &mut store,
                &host,
                &mut owner,
                &candidate,
                Compression::IfSmaller
            ),
            revision + 1
        );
        read(&store, &host, &owner, &candidate);
    }
}

#[test]
fn authentication_precedes_encoding_validation_and_damaged_records_can_be_replaced() {
    let (host, mut owner, mut store) = setup();
    let original = synthetic_json();
    assert_eq!(
        write_with_compression(
            &mut store,
            &host,
            &mut owner,
            &original,
            Compression::IfSmaller
        ),
        1
    );
    let raw = codec::encode(b"synthetic raw record", Compression::Disabled).unwrap();
    let compressed = codec::encode(&original, Compression::IfSmaller).unwrap();
    assert_eq!(compressed[1], 1);
    let mut corruptions = Vec::new();
    corruptions.push(raw[..crate::ENCODED_HEADER_BYTES - 1].to_vec());
    for (offset, replacement) in [(0, 0xff), (1, 0xff)] {
        let mut damaged = raw.to_vec();
        damaged[offset] = replacement;
        corruptions.push(damaged);
    }
    let mut oversized = raw.to_vec();
    oversized[2..6].copy_from_slice(&u32::MAX.to_be_bytes());
    corruptions.push(oversized);
    let mut wrong_length = raw.to_vec();
    wrong_length[2..6].copy_from_slice(&1_u32.to_be_bytes());
    corruptions.push(wrong_length);
    let mut trailing = compressed.to_vec();
    trailing.push(0);
    corruptions.push(trailing);
    let mut missing_payload = compressed.to_vec();
    missing_payload.truncate(crate::ENCODED_HEADER_BYTES);
    missing_payload[6..crate::ENCODED_HEADER_BYTES].copy_from_slice(&0_u32.to_be_bytes());
    corruptions.push(missing_payload);
    let mut insufficient_output = compressed.to_vec();
    insufficient_output[2..6].copy_from_slice(&1_u32.to_be_bytes());
    corruptions.push(insufficient_output);
    // These lengths pass the envelope bounds and exercise the decoder itself:
    // a fixed output that is too short and a decoded length below the declaration.
    for length in [original.len() - 1, original.len() + 1] {
        let mut wrong_output_length = compressed.to_vec();
        wrong_output_length[2..6].copy_from_slice(&(length as u32).to_be_bytes());
        corruptions.push(wrong_output_length);
    }
    let mut broken_block = compressed.to_vec();
    broken_block.truncate(crate::ENCODED_HEADER_BYTES);
    broken_block.push(0xff);
    broken_block[6..crate::ENCODED_HEADER_BYTES].copy_from_slice(&1_u32.to_be_bytes());
    corruptions.push(broken_block);

    let mut revision = 1;
    for malformed in corruptions {
        let authentic = owner
            .key
            .seal(&store.associated_data, Zeroizing::new(malformed))
            .unwrap();
        let mut unauthenticated = copy_record(&authentic);
        let last = unauthenticated.ciphertext.last_mut().unwrap();
        *last ^= 1;
        store.current.as_mut().unwrap().protected = unauthenticated;
        rejected(store.begin_read(&host, &owner), ProtectionError::Integrity);
        assert_eq!(store.revision(), revision);

        store.current.as_mut().unwrap().protected = authentic;
        let damaged = copy_record(current(&store));
        rejected(
            store.begin_read(&host, &owner),
            ProtectionError::InvalidEncoding,
        );
        assert_eq!(store.revision(), revision);
        assert_eq!(current(&store).nonce, damaged.nonce);
        assert_eq!(current(&store).ciphertext, damaged.ciphertext);
        revision += 1;
        assert_eq!(
            write_with_compression(
                &mut store,
                &host,
                &mut owner,
                &original,
                Compression::IfSmaller
            ),
            revision
        );
        read(&store, &host, &owner, &original);
    }
    assert_eq!(
        write_with_compression(
            &mut store,
            &host,
            &mut owner,
            b"fresh record after authenticated encoding failures",
            Compression::IfSmaller
        ),
        revision + 1
    );
    read(
        &store,
        &host,
        &owner,
        b"fresh record after authenticated encoding failures",
    );
}
