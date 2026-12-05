use super::*;

fn policy(receipt: &ProviderRecordReceipt, purposes: &str) -> ProviderCallPolicy {
    ProviderCallPolicy::from_hex(
        &receipt.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&SNAPSHOT_HASH),
        purposes,
    )
    .unwrap()
}

fn pending(receipt: &ProviderRecordReceipt, request: &StartupKeyRequest) -> PendingProviderCall {
    ProviderCallPlan::from_hex(
        &receipt.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &caller_public_key(),
    )
    .unwrap()
    .challenge(&request.encode())
    .unwrap()
}

#[test]
fn caller_proofs_bind_each_fresh_provider_challenge_and_reject_tampering_then_new_calls_recover() {
    let directory = Directory::new();
    let receipt = store(&directory, NORMAL);
    let retained = identity(&directory.path());
    let caller = policy(&receipt, "startup,storage");
    let original = request(&receipt, StartupKeyPurpose::Startup);
    let first = pending(&receipt, &original);
    let challenge = *first.challenge();
    assert_eq!(&challenge[..16], b"EKDYSCAL\0\0\0\0\0\0\0\0");
    assert_eq!(
        &challenge[16..48],
        &parse_hex::<32>(&receipt.record_hash).unwrap()
    );
    assert_eq!(&challenge[48..64], &DEPLOYMENT_ID);
    assert_eq!(&challenge[64..176], &original.encode());
    assert_ne!(&challenge[176..208], &[0; 32]);
    assert_eq!(
        &challenge[208..240],
        &parse_hex::<32>(&caller_public_key()).unwrap()
    );
    let proof = caller
        .authorize(Zeroizing::new(CALLER_SEED), &challenge)
        .unwrap();
    // The expected signature is independently constructed over the complete
    // published frame and its literal domain, rather than a re-encoded subset.
    let mut expected_message = b"Ekdys provider caller proof\0\x01".to_vec();
    expected_message.extend_from_slice(&challenge);
    let key = Ed25519KeyPair::from_seed_unchecked(&CALLER_SEED).unwrap();
    assert_eq!(proof.as_ref(), key.sign(&expected_message).as_ref());
    let authorized = first.authorize(&proof).unwrap();
    accepts_root(
        original,
        respond(&directory.path(), &master(), authorized).unwrap(),
    );

    // A saved valid proof is not a reusable bearer credential, including for
    // exactly the same host request and public selection in another lifetime.
    let query = request(&receipt, StartupKeyPurpose::Storage);
    let old = pending(&receipt, &query);
    let saved = caller
        .authorize(Zeroizing::new(CALLER_SEED), old.challenge())
        .unwrap();
    let fresh = pending(&receipt, &query);
    assert_ne!(old.challenge(), fresh.challenge());
    assert_eq!(
        fresh.authorize(&saved).err(),
        Some("provider_call_signature")
    );
    let mut damaged = *saved;
    damaged[0] ^= 1;
    assert_eq!(
        old.authorize(&damaged).err(),
        Some("provider_call_signature")
    );

    // Faulty or adversarial transport may change public metadata after the
    // provider emits it. Even fields a signer can legitimately vary cannot
    // authorize the provider's original frame with their altered signature.
    for offset in [80, 144, 176, 207] {
        let call = pending(&receipt, &query);
        let mut changed = *call.challenge();
        changed[offset] ^= 1;
        let signed = caller.authorize(Zeroizing::new(CALLER_SEED), &changed);
        if let Ok(signed) = signed {
            assert_eq!(
                call.authorize(&signed).err(),
                Some("provider_call_signature")
            );
        } else {
            assert_eq!(signed.err(), Some("provider_call_selection"));
        }
    }
    assert_eq!(identity(&directory.path()), retained);
    let fresh = pending(&receipt, &query);
    let signed = caller
        .authorize(Zeroizing::new(CALLER_SEED), fresh.challenge())
        .unwrap();
    accepts_root(
        query,
        respond(
            &directory.path(),
            &master(),
            fresh.authorize(&signed).unwrap(),
        )
        .unwrap(),
    );
    assert_eq!(identity(&directory.path()), retained);
    directory.assert_only_record();
}

#[test]
fn independent_caller_selection_and_both_purpose_ceilings_refuse_then_correct_calls_recover() {
    let directory = Directory::new();
    let receipt = store(&directory, "startup,storage");
    let retained = identity(&directory.path());
    let query = request(&receipt, StartupKeyPurpose::Storage);
    let call = pending(&receipt, &query);
    let challenge = *call.challenge();
    for (hash, deployment, snapshot, purposes) in [
        (encode_hex(&[32; 32]), DEPLOYMENT_ID, SNAPSHOT_HASH, NORMAL),
        (receipt.record_hash.clone(), [20; 16], SNAPSHOT_HASH, NORMAL),
        (receipt.record_hash.clone(), DEPLOYMENT_ID, [32; 32], NORMAL),
        (
            receipt.record_hash.clone(),
            DEPLOYMENT_ID,
            SNAPSHOT_HASH,
            "startup",
        ),
        (
            receipt.record_hash.clone(),
            DEPLOYMENT_ID,
            SNAPSHOT_HASH,
            "recovery",
        ),
    ] {
        let selected = ProviderCallPolicy::from_hex(
            &hash,
            &encode_hex(&deployment),
            &encode_hex(&snapshot),
            purposes,
        )
        .unwrap();
        assert_eq!(
            selected
                .authorize(Zeroizing::new(CALLER_SEED), &challenge)
                .err(),
            Some("provider_call_selection")
        );
    }
    let selected = policy(&receipt, NORMAL);
    for offset in [0, 8, 15, 64, 72, 73] {
        let mut changed = challenge;
        changed[offset] ^= 0xff;
        assert_eq!(
            selected
                .authorize(Zeroizing::new(CALLER_SEED), &changed)
                .err(),
            Some("invalid_provider_call_challenge")
        );
    }
    for offset in [16, 47, 48, 63, 80, 111, 112, 143] {
        let mut changed = challenge;
        changed[offset] ^= 1;
        assert_eq!(
            selected
                .authorize(Zeroizing::new(CALLER_SEED), &changed)
                .err(),
            Some("provider_call_selection")
        );
    }
    let mut changed = challenge;
    changed[176..208].fill(0);
    assert_eq!(
        selected
            .authorize(Zeroizing::new(CALLER_SEED), &changed)
            .err(),
        Some("provider_call_selection")
    );
    let mut changed = challenge;
    changed[208] ^= 1;
    assert_eq!(
        selected
            .authorize(Zeroizing::new(CALLER_SEED), &changed)
            .err(),
        Some("provider_call_identity")
    );
    assert_eq!(
        selected
            .authorize(Zeroizing::new([102; 32]), &challenge)
            .err(),
        Some("provider_call_identity")
    );
    assert_eq!(
        selected
            .authorize(Zeroizing::new([0; 32]), &challenge)
            .err(),
        Some("invalid_provider_call_key")
    );

    // Broader caller approval cannot enlarge the authenticated record's ACL.
    for purpose in [
        StartupKeyPurpose::StateRecovery,
        StartupKeyPurpose::Maintenance,
    ] {
        let denied = request(&receipt, purpose);
        let attempt = pending(&receipt, &denied);
        let proof = selected
            .authorize(Zeroizing::new(CALLER_SEED), attempt.challenge())
            .unwrap();
        assert_eq!(
            respond(
                &directory.path(),
                &master(),
                attempt.authorize(&proof).unwrap()
            )
            .err(),
            Some("provider_record_request")
        );
    }
    let denied = request(&receipt, StartupKeyPurpose::Recovery);
    let attempt = pending(&receipt, &denied);
    assert_eq!(
        selected
            .authorize(Zeroizing::new(CALLER_SEED), attempt.challenge())
            .err(),
        Some("provider_call_selection")
    );
    assert_eq!(identity(&directory.path()), retained);
    let proof = selected
        .authorize(Zeroizing::new(CALLER_SEED), call.challenge())
        .unwrap();
    accepts_root(
        query,
        respond(
            &directory.path(),
            &master(),
            call.authorize(&proof).unwrap(),
        )
        .unwrap(),
    );
    assert_eq!(identity(&directory.path()), retained);
}

#[test]
fn self_selected_caller_trust_cannot_replace_the_record_binding_and_rewrapping_preserves_it() {
    let source = Directory::new();
    let receipt = store(&source, NORMAL);
    let retained = identity(&source.path());
    let query = request(&receipt, StartupKeyPurpose::Startup);
    let attacker_seed = [102; 32];
    let attacker_key = public_key(&attacker_seed).unwrap();
    let attacker = ProviderCallPlan::from_hex(
        &receipt.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &attacker_key,
    )
    .unwrap();
    let changed_trust = attacker.challenge(&query.encode()).unwrap();
    let selected = policy(&receipt, NORMAL);
    let proof = selected
        .authorize(Zeroizing::new(attacker_seed), changed_trust.challenge())
        .unwrap();
    let authorized = changed_trust.authorize(&proof).unwrap();
    assert_eq!(
        respond(&source.path(), &master(), authorized).err(),
        Some("provider_record_caller_denied")
    );
    assert_eq!(identity(&source.path()), retained);

    let destination = Directory::new();
    let wrapped = rewrap_record(&source, &receipt, &destination).unwrap();
    let wrapped_identity = identity(&destination.path());
    let selected = policy(&wrapped, NORMAL);
    let caller = ProviderCallPlan::from_hex(
        &wrapped.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &caller_public_key(),
    )
    .unwrap();
    let attempt = caller.challenge(&query.encode()).unwrap();
    let proof = selected
        .authorize(Zeroizing::new(CALLER_SEED), attempt.challenge())
        .unwrap();
    let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));
    accepts_root(
        query,
        respond(
            &destination.path(),
            &new_master,
            attempt.authorize(&proof).unwrap(),
        )
        .unwrap(),
    );
    let query = request(&receipt, StartupKeyPurpose::Storage);
    let attacker = ProviderCallPlan::from_hex(
        &wrapped.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &attacker_key,
    )
    .unwrap();
    let attempt = attacker.challenge(&query.encode()).unwrap();
    let proof = selected
        .authorize(Zeroizing::new(attacker_seed), attempt.challenge())
        .unwrap();
    assert_eq!(
        respond(
            &destination.path(),
            &new_master,
            attempt.authorize(&proof).unwrap()
        )
        .err(),
        Some("provider_record_caller_denied")
    );
    let attempt = caller.challenge(&query.encode()).unwrap();
    let proof = selected
        .authorize(Zeroizing::new(CALLER_SEED), attempt.challenge())
        .unwrap();
    accepts_root(
        query,
        respond(
            &destination.path(),
            &new_master,
            attempt.authorize(&proof).unwrap(),
        )
        .unwrap(),
    );
    assert_eq!(identity(&source.path()), retained);
    assert_eq!(identity(&destination.path()), wrapped_identity);
    source.assert_only_record();
    destination.assert_only_record();
}

#[test]
fn invalid_public_inputs_and_old_record_shape_never_create_an_alternate_authority() {
    for caller in ["".to_owned(), "00".repeat(32), "AA".repeat(32)] {
        assert_eq!(
            ProviderCallPlan::from_hex(
                &encode_hex(&SNAPSHOT_HASH),
                &encode_hex(&DEPLOYMENT_ID),
                &caller
            )
            .err(),
            Some("invalid_provider_call_key")
        );
        assert_eq!(
            ProviderRecordPlan::from_hex(
                &encode_hex(&DEPLOYMENT_ID),
                &encode_hex(&SNAPSHOT_HASH),
                "startup",
                &caller
            )
            .err(),
            Some("invalid_provider_call_key")
        );
    }
    assert_eq!(
        ProviderCallPlan::from_hex(
            &"00".repeat(32),
            &encode_hex(&DEPLOYMENT_ID),
            &caller_public_key()
        )
        .err(),
        Some("invalid_provider_record_hash")
    );
    for purposes in ["", "startup,", "startup,startup", "recovery,storage", "all"] {
        assert_eq!(
            ProviderCallPolicy::from_hex(
                &encode_hex(&SNAPSHOT_HASH),
                &encode_hex(&DEPLOYMENT_ID),
                &encode_hex(&SNAPSHOT_HASH),
                purposes
            )
            .err(),
            Some("invalid_provider_record_purposes")
        );
    }
    let directory = Directory::new();
    assert_eq!(
        ProviderRecordPlan::from_hex(
            &encode_hex(&DEPLOYMENT_ID),
            &encode_hex(&SNAPSHOT_HASH),
            "startup",
            &public_key(&SIGNING_SEED).unwrap()
        )
        .unwrap()
        .store(
            &directory.path(),
            &master(),
            Zeroizing::new(SIGNING_SEED),
            Zeroizing::new(SUPPLIED_ROOT)
        )
        .err(),
        Some("provider_record_key_reuse")
    );
    assert!(!directory.path().exists());
    let receipt = store(&directory, NORMAL);
    let retained = identity(&directory.path());
    let current = open(
        std::str::from_utf8(&retained.6).unwrap(),
        &master(),
        &bind_deployment(&DEPLOYMENT_ID),
    )
    .unwrap();
    // Authenticate a real prior 128B record shape with the old field layout.
    // It must be rejected, without an old decoder or a missing-caller default.
    let mut prior = Zeroizing::new([0; 128]);
    prior.copy_from_slice(&current[..128]);
    let mut envelope = [0; 176];
    master()
        .seal_payload(
            DOMAIN,
            &bind_deployment(&DEPLOYMENT_ID),
            &mut *prior,
            &mut envelope,
        )
        .unwrap();
    let ciphertext = encode_hex(&envelope);
    directory.write_ciphertext(ciphertext.as_bytes());
    let legacy_receipt = ProviderRecordReceipt {
        record_hash: encode_hex(&record_hash(&ciphertext)),
        provider_public_key: receipt.provider_public_key.clone(),
    };
    let query = request(&receipt, StartupKeyPurpose::Startup);
    let attempt = pending(&legacy_receipt, &query);
    let proof = policy(&legacy_receipt, NORMAL)
        .authorize(Zeroizing::new(CALLER_SEED), attempt.challenge())
        .unwrap();
    assert_eq!(
        respond(
            &directory.path(),
            &master(),
            attempt.authorize(&proof).unwrap()
        )
        .err(),
        Some("invalid_provider_record")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), ciphertext.as_bytes());
    // Only the fault fixture restores the original. The production refusal
    // performs neither migration, automatic initialization nor compensation.
    directory.write_ciphertext(&retained.6);
    let query = request(&receipt, StartupKeyPurpose::Startup);
    let attempt = pending(&receipt, &query);
    let proof = policy(&receipt, NORMAL)
        .authorize(Zeroizing::new(CALLER_SEED), attempt.challenge())
        .unwrap();
    accepts_root(
        query,
        respond(
            &directory.path(),
            &master(),
            attempt.authorize(&proof).unwrap(),
        )
        .unwrap(),
    );
    directory.assert_only_record();
}
