use super::*;

const NEW_SNAPSHOT: [u8; 32] = [37; 32];
const NEW_ROOT: [u8; 32] = [73; 32];

fn root_plan(receipt: &ProviderRecordReceipt, snapshot: &[u8; 32]) -> ProviderRootPlan {
    ProviderRootPlan::from_hex(
        &receipt.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(snapshot),
    )
    .unwrap()
}

fn replace_root(
    source: &Directory,
    receipt: &ProviderRecordReceipt,
    destination: &Directory,
) -> Result<ProviderRecordReceipt, &'static str> {
    root_plan(receipt, &NEW_SNAPSHOT).store(
        &source.path(),
        &master(),
        &destination.path(),
        Zeroizing::new(NEW_MASTER),
        Zeroizing::new(NEW_ROOT),
    )
}

fn root_request(
    receipt: &ProviderRecordReceipt,
    purpose: StartupKeyPurpose,
    snapshot: &[u8; 32],
) -> StartupKeyRequest {
    StartupKeyRequest::from_hex(
        purpose,
        &encode_hex(snapshot),
        &encode_hex(&DEPLOYMENT_ID),
        StartupProviderTrust::from_hex(&receipt.provider_public_key).unwrap(),
    )
    .unwrap()
}

fn authorize_root(
    receipt: &ProviderRecordReceipt,
    request: &StartupKeyRequest,
    purposes: &str,
    caller_seed: [u8; 32],
) -> AuthorizedProviderCall {
    let pending = ProviderCallPlan::from_hex(
        &receipt.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &public_key(&caller_seed).unwrap(),
    )
    .unwrap()
    .challenge(&request.encode())
    .unwrap();
    let policy = ProviderCallPolicy::from_hex(
        &receipt.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&NEW_SNAPSHOT),
        purposes,
    )
    .unwrap();
    let proof = policy
        .authorize(Zeroizing::new(caller_seed), pending.challenge())
        .unwrap();
    pending.authorize(&proof).unwrap()
}

fn accepts_new_root(
    request: StartupKeyRequest,
    response: Zeroizing<[u8; provider::RESPONSE_BYTES]>,
) {
    assert!(request.accept(response).unwrap().matches_key(&NEW_ROOT));
}

#[test]
fn root_changes_preserve_identity_policy_and_independent_old_and_new_calls() {
    for (purposes, allowed, denied) in [
        (
            NORMAL,
            &[
                StartupKeyPurpose::Startup,
                StartupKeyPurpose::Storage,
                StartupKeyPurpose::StateRecovery,
                StartupKeyPurpose::Maintenance,
            ][..],
            StartupKeyPurpose::Recovery,
        ),
        (
            "recovery",
            &[StartupKeyPurpose::Recovery][..],
            StartupKeyPurpose::Startup,
        ),
    ] {
        let source = Directory::new();
        let original = store(&source, purposes);
        let source_retained = identity(&source.path());
        let destination = Directory::new();
        let changed = replace_root(&source, &original, &destination).unwrap();
        let destination_retained = identity(&destination.path());
        let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));
        assert_ne!(changed.record_hash, original.record_hash);
        assert_eq!(changed.provider_public_key, original.provider_public_key);
        let old_payload = open(
            std::str::from_utf8(&source_retained.6).unwrap(),
            &master(),
            &bind_deployment(&DEPLOYMENT_ID),
        )
        .unwrap();
        let new_payload = open(
            std::str::from_utf8(&destination_retained.6).unwrap(),
            &new_master,
            &bind_deployment(&DEPLOYMENT_ID),
        )
        .unwrap();
        for offset in 0..PLAINTEXT_BYTES {
            if !ROOT.contains(&offset) && !SNAPSHOT.contains(&offset) {
                assert!(
                    old_payload[offset] == new_payload[offset],
                    "provider_root_payload_changed"
                );
            }
        }
        assert!(new_payload[ROOT] == NEW_ROOT);
        assert!(new_payload[SNAPSHOT] == NEW_SNAPSHOT);
        for &purpose in allowed {
            let fresh = root_request(&changed, purpose, &NEW_SNAPSHOT);
            let signed = respond(
                &destination.path(),
                &new_master,
                authorize_root(&changed, &fresh, purposes, CALLER_SEED),
            )
            .unwrap();
            let another = root_request(&changed, purpose, &NEW_SNAPSHOT);
            assert_eq!(
                another.accept(Zeroizing::new(*signed)).err(),
                Some("startup_provider_challenge")
            );
            accepts_new_root(fresh, signed);
            let old = request(&original, purpose);
            let signed = response(&source, &original, &old).unwrap();
            accepts_root(old, signed);
            for (directory, receipt, key, snapshot) in [
                (&source, &original, master(), NEW_SNAPSHOT),
                (
                    &destination,
                    &changed,
                    AuthorizationKey::new(Zeroizing::new(NEW_MASTER)),
                    SNAPSHOT_HASH,
                ),
            ] {
                let wrong = root_request(receipt, purpose, &snapshot);
                assert_eq!(
                    respond_selected(
                        &directory.path(),
                        &receipt.record_hash,
                        &encode_hex(&DEPLOYMENT_ID),
                        &key,
                        &wrong.encode()
                    )
                    .err(),
                    Some("provider_record_request")
                );
            }
        }
        let denied = root_request(&changed, denied, &NEW_SNAPSHOT);
        assert_eq!(
            respond_selected(
                &destination.path(),
                &changed.record_hash,
                &encode_hex(&DEPLOYMENT_ID),
                &new_master,
                &denied.encode()
            )
            .err(),
            Some("provider_record_request")
        );
        let fresh = root_request(&changed, allowed[0], &NEW_SNAPSHOT);
        assert_eq!(
            respond(
                &destination.path(),
                &new_master,
                authorize_root(&changed, &fresh, purposes, [103; 32])
            )
            .err(),
            Some("provider_record_caller_denied")
        );
        let pending = ProviderCallPlan::from_hex(
            &changed.record_hash,
            &encode_hex(&DEPLOYMENT_ID),
            &caller_public_key(),
        )
        .unwrap()
        .challenge(&fresh.encode())
        .unwrap();
        for (hash, snapshot) in [
            (&original.record_hash, NEW_SNAPSHOT),
            (&changed.record_hash, SNAPSHOT_HASH),
        ] {
            let previous = ProviderCallPolicy::from_hex(
                hash,
                &encode_hex(&DEPLOYMENT_ID),
                &encode_hex(&snapshot),
                purposes,
            )
            .unwrap();
            assert_eq!(
                previous
                    .authorize(Zeroizing::new(CALLER_SEED), pending.challenge())
                    .err(),
                Some("provider_call_selection")
            );
        }
        let signed = respond(
            &destination.path(),
            &new_master,
            authorize_root(&changed, &fresh, purposes, CALLER_SEED),
        )
        .unwrap();
        accepts_new_root(fresh, signed);
        let confirmed = replace_root(&source, &original, &destination).unwrap();
        assert_eq!(confirmed.record_hash, changed.record_hash);
        assert_eq!(confirmed.provider_public_key, changed.provider_public_key);
        assert_eq!(identity(&source.path()), source_retained);
        assert_eq!(identity(&destination.path()), destination_retained);
        source.assert_only_record();
        destination.assert_only_record();
    }
}

#[test]
fn root_replacement_never_turns_refusals_into_ready_and_explicit_rewrap_remains_usable() {
    for (refusal, expected) in [
        (ProviderRefusal::Locked, "startup_provider_locked"),
        (ProviderRefusal::Missing, "startup_provider_missing"),
        (ProviderRefusal::Unavailable, "startup_provider_unavailable"),
    ] {
        for (purposes, purpose) in [
            (NORMAL, StartupKeyPurpose::Startup),
            ("recovery", StartupKeyPurpose::Recovery),
        ] {
            let source = Directory::new();
            let original = plan(purposes)
                .store_refusal(
                    &source.path(),
                    &master(),
                    Zeroizing::new(SIGNING_SEED),
                    refusal,
                )
                .unwrap();
            let retained = identity(&source.path());
            let destination = Directory::new();
            for (snapshot, new_master, root) in [
                (NEW_SNAPSHOT, NEW_MASTER, NEW_ROOT),
                (SNAPSHOT_HASH, NEW_MASTER, SIGNING_SEED),
                (SNAPSHOT_HASH, NEW_MASTER, CALLER_SEED),
                (SNAPSHOT_HASH, CALLER_SEED, NEW_ROOT),
            ] {
                assert_eq!(
                    root_plan(&original, &snapshot)
                        .store(
                            &source.path(),
                            &master(),
                            &destination.path(),
                            Zeroizing::new(new_master),
                            Zeroizing::new(root)
                        )
                        .err(),
                    Some("provider_record_root_unavailable")
                );
                assert_eq!(identity(&source.path()), retained);
                assert!(!destination.path().exists());
            }
            let old = request(&original, purpose);
            let signed = response(&source, &original, &old).unwrap();
            assert_eq!(old.accept(signed).err(), Some(expected));
            let wrapped = rewrap_record(&source, &original, &destination).unwrap();
            assert_eq!(wrapped.provider_public_key, original.provider_public_key);
            let query = request(&wrapped, purpose);
            let signed = respond_selected(
                &destination.path(),
                &wrapped.record_hash,
                &encode_hex(&DEPLOYMENT_ID),
                &AuthorizationKey::new(Zeroizing::new(NEW_MASTER)),
                &query.encode(),
            )
            .unwrap();
            assert_eq!(signed[9], refusal as u8);
            assert!(signed[32..96] == [0; 64]);
            assert_eq!(query.accept(signed).err(), Some(expected));
            assert_eq!(identity(&source.path()), retained);
            source.assert_only_record();
            destination.assert_only_record();
        }
    }
}

#[test]
fn root_selection_and_secret_roles_fail_in_order_without_changing_records() {
    let hash = encode_hex(&[11; 32]);
    let deployment = encode_hex(&DEPLOYMENT_ID);
    let snapshot = encode_hex(&NEW_SNAPSHOT);
    for (hash, deployment, snapshot, expected) in [
        (
            "00".to_owned(),
            deployment.clone(),
            snapshot.clone(),
            "invalid_provider_record_hash",
        ),
        (
            encode_hex(&[0; 32]),
            deployment.clone(),
            snapshot.clone(),
            "invalid_provider_record_hash",
        ),
        (
            hash.clone(),
            "gg".repeat(16),
            snapshot.clone(),
            "invalid_provider_record_deployment",
        ),
        (
            hash.clone(),
            encode_hex(&[0; 16]),
            snapshot.clone(),
            "invalid_provider_record_deployment",
        ),
        (
            hash.clone(),
            deployment.clone(),
            "00".to_owned(),
            "invalid_provider_record_snapshot",
        ),
        (
            hash.clone(),
            deployment.clone(),
            encode_hex(&[0; 32]),
            "invalid_provider_record_snapshot",
        ),
        (
            hash.clone(),
            deployment.clone(),
            "gg".repeat(32),
            "invalid_provider_record_snapshot",
        ),
        (
            hash.clone(),
            deployment.clone(),
            "aB".repeat(32),
            "invalid_provider_record_snapshot",
        ),
    ] {
        assert_eq!(
            ProviderRootPlan::from_hex(&hash, &deployment, &snapshot).err(),
            Some(expected)
        );
    }
    let plan = ProviderRootPlan::from_hex(&hash, &deployment, &snapshot).unwrap();
    let missing_directory = Directory::new();
    let missing = missing_directory.0.join("not-a-directory/provider.enc");
    for (old, new, root, expected) in [
        ([0; 32], [0; 32], [0; 32], "provider_record_key_invalid"),
        ([0; 32], NEW_MASTER, NEW_ROOT, "provider_record_key_invalid"),
        (MASTER, [0; 32], NEW_ROOT, "provider_record_key_invalid"),
        (MASTER, MASTER, [0; 32], "provider_record_key_unchanged"),
        (MASTER, NEW_MASTER, [0; 32], "provider_record_key_invalid"),
        (MASTER, NEW_MASTER, MASTER, "provider_record_key_reuse"),
        (MASTER, NEW_MASTER, NEW_MASTER, "provider_record_key_reuse"),
    ] {
        assert_eq!(
            plan.store(
                &missing,
                &AuthorizationKey::new(Zeroizing::new(old)),
                &missing_directory.path(),
                Zeroizing::new(new),
                Zeroizing::new(root)
            )
            .err(),
            Some(expected)
        );
        assert!(!missing_directory.path().exists());
    }
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let retained = identity(&source.path());
    let destination = Directory::new();
    for (hash, deployment, snapshot, old, new, root, expected) in [
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            SNAPSHOT_HASH,
            MASTER,
            NEW_MASTER,
            SUPPLIED_ROOT,
            "provider_record_root_unchanged",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            SNAPSHOT_HASH,
            MASTER,
            NEW_MASTER,
            NEW_ROOT,
            "provider_record_snapshot_unchanged",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            NEW_SNAPSHOT,
            MASTER,
            NEW_MASTER,
            SIGNING_SEED,
            "provider_record_key_reuse",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            NEW_SNAPSHOT,
            MASTER,
            SIGNING_SEED,
            NEW_ROOT,
            "provider_record_key_reuse",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            NEW_SNAPSHOT,
            MASTER,
            SUPPLIED_ROOT,
            NEW_ROOT,
            "provider_record_key_reuse",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            SNAPSHOT_HASH,
            MASTER,
            NEW_MASTER,
            CALLER_SEED,
            "provider_record_key_reuse",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            SNAPSHOT_HASH,
            MASTER,
            CALLER_SEED,
            SUPPLIED_ROOT,
            "provider_record_key_reuse",
        ),
        (
            hash.clone(),
            DEPLOYMENT_ID,
            NEW_SNAPSHOT,
            MASTER,
            NEW_MASTER,
            CALLER_SEED,
            "provider_record_mismatch",
        ),
        (
            original.record_hash.clone(),
            [20; 16],
            NEW_SNAPSHOT,
            MASTER,
            NEW_MASTER,
            SIGNING_SEED,
            "provider_record_integrity",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            NEW_SNAPSHOT,
            [44; 32],
            NEW_MASTER,
            SIGNING_SEED,
            "provider_record_integrity",
        ),
    ] {
        let selected =
            ProviderRootPlan::from_hex(&hash, &encode_hex(&deployment), &encode_hex(&snapshot))
                .unwrap();
        assert_eq!(
            selected
                .store(
                    &source.path(),
                    &AuthorizationKey::new(Zeroizing::new(old)),
                    &destination.path(),
                    Zeroizing::new(new),
                    Zeroizing::new(root)
                )
                .err(),
            Some(expected)
        );
        assert_eq!(identity(&source.path()), retained);
        assert!(!destination.path().exists());
    }
    let changed = replace_root(&source, &original, &destination).unwrap();
    let query = root_request(&changed, StartupKeyPurpose::Storage, &NEW_SNAPSHOT);
    let signed = respond(
        &destination.path(),
        &AuthorizationKey::new(Zeroizing::new(NEW_MASTER)),
        authorize_root(&changed, &query, NORMAL, CALLER_SEED),
    )
    .unwrap();
    accepts_new_root(query, signed);
    assert_eq!(identity(&source.path()), retained);
    source.assert_only_record();
    destination.assert_only_record();
}

#[test]
fn root_transfer_retains_owners_and_rejects_alias_third_content_and_corrupted_source() {
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let retained = identity(&source.path());
    let destination = Directory::new();
    for path in [source.path(), destination.path()] {
        let owner = Target::open(&path, Role::ProviderRecord).unwrap();
        owner.lock().unwrap();
        assert_eq!(
            replace_root(&source, &original, &destination).err(),
            Some("provider_record_busy")
        );
        assert_eq!(identity(&source.path()), retained);
        assert!(!destination.path().exists());
        drop(owner);
    }
    let alias = source
        .0
        .join("..")
        .join(source.0.file_name().unwrap())
        .join("other.enc");
    for target in [source.path(), alias.clone()] {
        assert_eq!(
            root_plan(&original, &NEW_SNAPSHOT)
                .store(
                    &source.path(),
                    &master(),
                    &target,
                    Zeroizing::new(NEW_MASTER),
                    Zeroizing::new(NEW_ROOT)
                )
                .err(),
            Some("provider_record_invalid_target")
        );
    }
    assert!(!alias.exists());
    symlink(source.path(), destination.path()).unwrap();
    assert_eq!(
        replace_root(&source, &original, &destination).err(),
        Some("provider_record_invalid_target")
    );
    fs::remove_file(destination.path()).unwrap();
    let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));
    let third = ProviderRecordPlan::from_hex(
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&NEW_SNAPSHOT),
        "storage",
        &caller_public_key(),
    )
    .unwrap()
    .store(
        &destination.path(),
        &new_master,
        Zeroizing::new(SIGNING_SEED),
        Zeroizing::new(NEW_ROOT),
    )
    .unwrap();
    let third_retained = identity(&destination.path());
    assert_eq!(
        replace_root(&source, &original, &destination).err(),
        Some("provider_record_exists")
    );
    let third_query = root_request(&third, StartupKeyPurpose::Storage, &NEW_SNAPSHOT);
    let third_signed = respond(
        &destination.path(),
        &new_master,
        authorize_root(&third, &third_query, "storage", CALLER_SEED),
    )
    .unwrap();
    accepts_new_root(third_query, third_signed);
    let recovered = Directory::new();
    let changed = replace_root(&source, &original, &recovered).unwrap();
    let target_retained = identity(&recovered.path());
    assert_eq!(identity(&source.path()), retained);
    assert_eq!(identity(&destination.path()), third_retained);
    // A previously authenticated target cannot replace a damaged source as the
    // authority for this operation, even when its exact plaintext would match.
    let mut damaged = retained.6.clone();
    damaged[CIPHERTEXT_CHARS - 1] = if damaged[CIPHERTEXT_CHARS - 1] == b'0' {
        b'1'
    } else {
        b'0'
    };
    source.write_ciphertext(&damaged);
    let damaged_retained = identity(&source.path());
    assert_eq!(
        replace_root(&source, &original, &recovered).err(),
        Some("provider_record_mismatch")
    );
    let damaged_hash = encode_hex(&record_hash(std::str::from_utf8(&damaged).unwrap()));
    let selected = ProviderRootPlan::from_hex(
        &damaged_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&NEW_SNAPSHOT),
    )
    .unwrap();
    assert_eq!(
        selected
            .store(
                &source.path(),
                &master(),
                &recovered.path(),
                Zeroizing::new(NEW_MASTER),
                Zeroizing::new(NEW_ROOT)
            )
            .err(),
        Some("provider_record_integrity")
    );
    assert_eq!(identity(&source.path()), damaged_retained);
    assert_eq!(identity(&recovered.path()), target_retained);
    let query = root_request(&changed, StartupKeyPurpose::Storage, &NEW_SNAPSHOT);
    let signed = respond(
        &recovered.path(),
        &new_master,
        authorize_root(&changed, &query, NORMAL, CALLER_SEED),
    )
    .unwrap();
    accepts_new_root(query, signed);
    let mut payload = open(
        std::str::from_utf8(&retained.6).unwrap(),
        &master(),
        &bind_deployment(&DEPLOYMENT_ID),
    )
    .unwrap();
    payload[RESERVED.start] = 1;
    let mut envelope = [0; ENVELOPE_BYTES];
    master()
        .seal_payload(
            DOMAIN,
            &bind_deployment(&DEPLOYMENT_ID),
            &mut payload[..PLAINTEXT_BYTES],
            &mut envelope,
        )
        .unwrap();
    let noncanonical = encode_hex(&envelope);
    source.write_ciphertext(noncanonical.as_bytes());
    let noncanonical_retained = identity(&source.path());
    let selected = ProviderRootPlan::from_hex(
        &encode_hex(&record_hash(&noncanonical)),
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&NEW_SNAPSHOT),
    )
    .unwrap();
    assert_eq!(
        selected
            .store(
                &source.path(),
                &master(),
                &recovered.path(),
                Zeroizing::new(NEW_MASTER),
                Zeroizing::new(NEW_ROOT)
            )
            .err(),
        Some("invalid_provider_record")
    );
    assert_eq!(identity(&source.path()), noncanonical_retained);
    assert_eq!(identity(&recovered.path()), target_retained);
    source.write_ciphertext(&retained.6);
    let restored = identity(&source.path());
    let fresh = Directory::new();
    let updated = replace_root(&source, &original, &fresh).unwrap();
    let query = root_request(&updated, StartupKeyPurpose::Storage, &NEW_SNAPSHOT);
    let signed = respond(
        &fresh.path(),
        &new_master,
        authorize_root(&updated, &query, NORMAL, CALLER_SEED),
    )
    .unwrap();
    accepts_new_root(query, signed);
    assert_eq!(identity(&source.path()), restored);
    assert_eq!(identity(&destination.path()), third_retained);
    assert_eq!(identity(&recovered.path()), target_retained);
    source.assert_only_record();
    destination.assert_only_record();
    recovered.assert_only_record();
    fresh.assert_only_record();
}
