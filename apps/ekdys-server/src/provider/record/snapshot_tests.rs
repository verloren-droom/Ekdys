use super::*;

const NEW_SNAPSHOT: [u8; 32] = [37; 32];

fn snapshot_plan(receipt: &ProviderRecordReceipt, snapshot: &[u8; 32]) -> ProviderSnapshotPlan {
    ProviderSnapshotPlan::from_hex(
        &receipt.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(snapshot),
    )
    .unwrap()
}

fn replace_snapshot(
    source: &Directory,
    receipt: &ProviderRecordReceipt,
    destination: &Directory,
) -> Result<ProviderRecordReceipt, &'static str> {
    snapshot_plan(receipt, &NEW_SNAPSHOT).store(
        &source.path(),
        &master(),
        &destination.path(),
        Zeroizing::new(NEW_MASTER),
    )
}

fn snapshot_request(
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

fn authorize_snapshot(
    receipt: &ProviderRecordReceipt,
    request: &StartupKeyRequest,
    snapshot: &[u8; 32],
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
        &encode_hex(snapshot),
        purposes,
    )
    .unwrap();
    let proof = policy
        .authorize(Zeroizing::new(caller_seed), pending.challenge())
        .unwrap();
    pending.authorize(&proof).unwrap()
}

fn expect_status(
    request: StartupKeyRequest,
    signed: Zeroizing<[u8; provider::RESPONSE_BYTES]>,
    status: Option<&'static str>,
) {
    match status {
        Some(expected) => assert_eq!(request.accept(signed).err(), Some(expected)),
        None => accepts_root(request, signed),
    }
}

#[test]
fn snapshot_changes_preserve_all_other_fields_and_ready_refusal_and_recovery_journeys() {
    for (refusal, expected) in [
        (None, None),
        (
            Some(ProviderRefusal::Locked),
            Some("startup_provider_locked"),
        ),
        (
            Some(ProviderRefusal::Missing),
            Some("startup_provider_missing"),
        ),
        (
            Some(ProviderRefusal::Unavailable),
            Some("startup_provider_unavailable"),
        ),
    ] {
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
            let original = match refusal {
                Some(refusal) => plan(purposes)
                    .store_refusal(
                        &source.path(),
                        &master(),
                        Zeroizing::new(SIGNING_SEED),
                        refusal,
                    )
                    .unwrap(),
                None => store(&source, purposes),
            };
            let retained = identity(&source.path());
            let destination = Directory::new();
            let changed = replace_snapshot(&source, &original, &destination).unwrap();
            assert_ne!(changed.record_hash, original.record_hash);
            assert_eq!(changed.provider_public_key, original.provider_public_key);
            let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));
            let target_retained = identity(&destination.path());
            let old_payload = open(
                std::str::from_utf8(&retained.6).unwrap(),
                &master(),
                &bind_deployment(&DEPLOYMENT_ID),
            )
            .unwrap();
            let new_payload = open(
                std::str::from_utf8(&target_retained.6).unwrap(),
                &new_master,
                &bind_deployment(&DEPLOYMENT_ID),
            )
            .unwrap();
            for offset in 0..PLAINTEXT_BYTES {
                if !SNAPSHOT.contains(&offset) {
                    assert!(
                        old_payload[offset] == new_payload[offset],
                        "provider_snapshot_payload_changed"
                    );
                }
            }
            assert_eq!(&new_payload[SNAPSHOT], &NEW_SNAPSHOT);
            for &purpose in allowed {
                let fresh = snapshot_request(&changed, purpose, &NEW_SNAPSHOT);
                let signed = respond(
                    &destination.path(),
                    &new_master,
                    authorize_snapshot(&changed, &fresh, &NEW_SNAPSHOT, purposes, CALLER_SEED),
                )
                .unwrap();
                expect_status(fresh, signed, expected);
                let old = request(&original, purpose);
                let signed = response(&source, &original, &old).unwrap();
                expect_status(old, signed, expected);
                for (directory, receipt, key, snapshot) in [
                    (&source, &original, master(), NEW_SNAPSHOT),
                    (
                        &destination,
                        &changed,
                        AuthorizationKey::new(Zeroizing::new(NEW_MASTER)),
                        SNAPSHOT_HASH,
                    ),
                ] {
                    let wrong = snapshot_request(receipt, purpose, &snapshot);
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
            let denied = snapshot_request(&changed, denied, &NEW_SNAPSHOT);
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
            let confirmed = replace_snapshot(&source, &original, &destination).unwrap();
            assert_eq!(confirmed.record_hash, changed.record_hash);
            assert_eq!(confirmed.provider_public_key, changed.provider_public_key);
            assert_eq!(identity(&source.path()), retained);
            assert_eq!(identity(&destination.path()), target_retained);
            source.assert_only_record();
            destination.assert_only_record();
        }
    }
}

#[test]
fn new_snapshot_requires_independent_new_selection_and_keeps_caller_and_nonce_checks() {
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let destination = Directory::new();
    let changed = replace_snapshot(&source, &original, &destination).unwrap();
    let retained = identity(&destination.path());
    let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));
    let fresh = snapshot_request(&changed, StartupKeyPurpose::Storage, &NEW_SNAPSHOT);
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
            NORMAL,
        )
        .unwrap();
        assert_eq!(
            previous
                .authorize(Zeroizing::new(CALLER_SEED), pending.challenge())
                .err(),
            Some("provider_call_selection")
        );
    }
    assert_eq!(
        respond(
            &destination.path(),
            &new_master,
            authorize_snapshot(&changed, &fresh, &NEW_SNAPSHOT, NORMAL, [103; 32])
        )
        .err(),
        Some("provider_record_caller_denied")
    );
    let signed = respond(
        &destination.path(),
        &new_master,
        authorize_snapshot(&changed, &fresh, &NEW_SNAPSHOT, NORMAL, CALLER_SEED),
    )
    .unwrap();
    let another = snapshot_request(&changed, StartupKeyPurpose::Storage, &NEW_SNAPSHOT);
    assert_eq!(
        another.accept(Zeroizing::new(*signed)).err(),
        Some("startup_provider_challenge")
    );
    accepts_root(fresh, signed);
    assert_eq!(identity(&destination.path()), retained);
}

#[test]
fn strict_snapshot_selection_and_zero_or_unchanged_masters_fail_before_record_io() {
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
            ProviderSnapshotPlan::from_hex(&hash, &deployment, &snapshot).err(),
            Some(expected)
        );
    }
    let plan = ProviderSnapshotPlan::from_hex(&hash, &deployment, &snapshot).unwrap();
    let directory = Directory::new();
    let missing = directory.0.join("not-a-directory/provider.enc");
    for (old, new, expected) in [
        ([0; 32], NEW_MASTER, "provider_record_key_invalid"),
        (MASTER, [0; 32], "provider_record_key_invalid"),
        (MASTER, MASTER, "provider_record_key_unchanged"),
    ] {
        assert_eq!(
            plan.store(
                &missing,
                &AuthorizationKey::new(Zeroizing::new(old)),
                &directory.path(),
                Zeroizing::new(new)
            )
            .err(),
            Some(expected)
        );
        assert!(!directory.path().exists());
    }
}

#[test]
fn unchanged_snapshot_bad_source_and_reused_master_leave_source_and_destination_intact() {
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let retained = identity(&source.path());
    let destination = Directory::new();
    for (hash, deployment, snapshot, old_master, new_master, expected) in [
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            SNAPSHOT_HASH,
            MASTER,
            NEW_MASTER,
            "provider_record_snapshot_unchanged",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            NEW_SNAPSHOT,
            MASTER,
            SIGNING_SEED,
            "provider_record_key_reuse",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            NEW_SNAPSHOT,
            MASTER,
            SUPPLIED_ROOT,
            "provider_record_key_reuse",
        ),
        (
            encode_hex(&[11; 32]),
            DEPLOYMENT_ID,
            NEW_SNAPSHOT,
            MASTER,
            NEW_MASTER,
            "provider_record_mismatch",
        ),
        (
            original.record_hash.clone(),
            [20; 16],
            NEW_SNAPSHOT,
            MASTER,
            NEW_MASTER,
            "provider_record_integrity",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            NEW_SNAPSHOT,
            [44; 32],
            NEW_MASTER,
            "provider_record_integrity",
        ),
    ] {
        let plan =
            ProviderSnapshotPlan::from_hex(&hash, &encode_hex(&deployment), &encode_hex(&snapshot))
                .unwrap();
        assert_eq!(
            plan.store(
                &source.path(),
                &AuthorizationKey::new(Zeroizing::new(old_master)),
                &destination.path(),
                Zeroizing::new(new_master)
            )
            .err(),
            Some(expected)
        );
        assert_eq!(identity(&source.path()), retained);
        assert!(!destination.path().exists());
    }
    let changed = replace_snapshot(&source, &original, &destination).unwrap();
    let target_retained = identity(&destination.path());
    // A confirmation still authenticates its source; an existing correct target
    // never becomes a fallback for a replaced or corrupted selected source.
    let mut damaged = retained.6.clone();
    damaged[CIPHERTEXT_CHARS - 1] = if damaged[CIPHERTEXT_CHARS - 1] == b'0' {
        b'1'
    } else {
        b'0'
    };
    source.write_ciphertext(&damaged);
    let damaged_source = identity(&source.path());
    assert_eq!(
        replace_snapshot(&source, &original, &destination).err(),
        Some("provider_record_mismatch")
    );
    let damaged_hash = encode_hex(&record_hash(std::str::from_utf8(&damaged).unwrap()));
    let plan = ProviderSnapshotPlan::from_hex(
        &damaged_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&NEW_SNAPSHOT),
    )
    .unwrap();
    assert_eq!(
        plan.store(
            &source.path(),
            &master(),
            &destination.path(),
            Zeroizing::new(NEW_MASTER)
        )
        .err(),
        Some("provider_record_integrity")
    );
    assert_eq!(identity(&source.path()), damaged_source);
    assert_eq!(identity(&destination.path()), target_retained);
    let fresh = snapshot_request(&changed, StartupKeyPurpose::Storage, &NEW_SNAPSHOT);
    let signed = respond(
        &destination.path(),
        &AuthorizationKey::new(Zeroizing::new(NEW_MASTER)),
        authorize_snapshot(&changed, &fresh, &NEW_SNAPSHOT, NORMAL, CALLER_SEED),
    )
    .unwrap();
    accepts_root(fresh, signed);
}

#[test]
fn busy_alias_and_third_content_preserve_owners_and_a_separate_destination_recovers() {
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let retained = identity(&source.path());
    let destination = Directory::new();
    for path in [source.path(), destination.path()] {
        let owner = Target::open(&path, Role::ProviderRecord).unwrap();
        owner.lock().unwrap();
        assert_eq!(
            replace_snapshot(&source, &original, &destination).err(),
            Some("provider_record_busy")
        );
        assert_eq!(identity(&source.path()), retained);
        assert!(!destination.path().exists());
    }
    let alias = source
        .0
        .join("..")
        .join(source.0.file_name().unwrap())
        .join("other.enc");
    for target in [source.path(), alias.clone()] {
        assert_eq!(
            snapshot_plan(&original, &NEW_SNAPSHOT)
                .store(
                    &source.path(),
                    &master(),
                    &target,
                    Zeroizing::new(NEW_MASTER)
                )
                .err(),
            Some("provider_record_invalid_target")
        );
    }
    assert!(!alias.exists());
    symlink(source.path(), destination.path()).unwrap();
    assert_eq!(
        replace_snapshot(&source, &original, &destination).err(),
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
        Zeroizing::new(SUPPLIED_ROOT),
    )
    .unwrap();
    let target_retained = identity(&destination.path());
    assert_eq!(
        replace_snapshot(&source, &original, &destination).err(),
        Some("provider_record_exists")
    );
    assert_eq!(identity(&source.path()), retained);
    assert_eq!(identity(&destination.path()), target_retained);
    let fresh = snapshot_request(&third, StartupKeyPurpose::Storage, &NEW_SNAPSHOT);
    let signed = respond(
        &destination.path(),
        &new_master,
        authorize_snapshot(&third, &fresh, &NEW_SNAPSHOT, "storage", CALLER_SEED),
    )
    .unwrap();
    accepts_root(fresh, signed);
    let recovered = Directory::new();
    let changed = replace_snapshot(&source, &original, &recovered).unwrap();
    let fresh = snapshot_request(&changed, StartupKeyPurpose::Storage, &NEW_SNAPSHOT);
    let signed = respond(
        &recovered.path(),
        &new_master,
        authorize_snapshot(&changed, &fresh, &NEW_SNAPSHOT, NORMAL, CALLER_SEED),
    )
    .unwrap();
    accepts_root(fresh, signed);
    assert_eq!(identity(&source.path()), retained);
    assert_eq!(identity(&destination.path()), target_retained);
    source.assert_only_record();
    destination.assert_only_record();
    recovered.assert_only_record();
}
