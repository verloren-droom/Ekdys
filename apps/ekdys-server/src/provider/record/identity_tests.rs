use super::*;

const NEW_SIGNING_SEED: [u8; 32] = [61; 32];
const NEW_CALLER_SEED: [u8; 32] = [103; 32];

fn identity_plan(source: &ProviderRecordReceipt, caller_seed: &[u8; 32]) -> ProviderIdentityPlan {
    ProviderIdentityPlan::from_hex(
        &source.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &public_key(caller_seed).unwrap(),
    )
    .unwrap()
}

fn replace_identity(
    source: &Directory,
    receipt: &ProviderRecordReceipt,
    destination: &Directory,
    caller_seed: &[u8; 32],
    seed: [u8; 32],
) -> Result<ProviderRecordReceipt, &'static str> {
    identity_plan(receipt, caller_seed).store(
        &source.path(),
        &master(),
        &destination.path(),
        Zeroizing::new(NEW_MASTER),
        Zeroizing::new(seed),
    )
}

fn authorize_identity(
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
    let caller = ProviderCallPolicy::from_hex(
        &receipt.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&SNAPSHOT_HASH),
        purposes,
    )
    .unwrap();
    let proof = caller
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
fn identity_changes_preserve_ready_refusal_and_recovery_policy_without_resupplying_roots() {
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
                vec![
                    StartupKeyPurpose::Startup,
                    StartupKeyPurpose::Storage,
                    StartupKeyPurpose::StateRecovery,
                    StartupKeyPurpose::Maintenance,
                ],
                StartupKeyPurpose::Recovery,
            ),
            (
                "recovery",
                vec![StartupKeyPurpose::Recovery],
                StartupKeyPurpose::Startup,
            ),
        ] {
            for (caller_seed, signing_seed) in [
                (CALLER_SEED, NEW_SIGNING_SEED),
                (NEW_CALLER_SEED, SIGNING_SEED),
                (NEW_CALLER_SEED, NEW_SIGNING_SEED),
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
                let changed =
                    replace_identity(&source, &original, &destination, &caller_seed, signing_seed)
                        .unwrap();
                assert_ne!(changed.record_hash, original.record_hash);
                assert_eq!(
                    changed.provider_public_key,
                    public_key(&signing_seed).unwrap()
                );
                let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));
                let target_identity = identity(&destination.path());
                let old_payload = open(
                    std::str::from_utf8(&retained.6).unwrap(),
                    &master(),
                    &bind_deployment(&DEPLOYMENT_ID),
                )
                .unwrap();
                let new_payload = open(
                    std::str::from_utf8(&target_identity.6).unwrap(),
                    &new_master,
                    &bind_deployment(&DEPLOYMENT_ID),
                )
                .unwrap();
                for offset in 0..PLAINTEXT_BYTES {
                    if !SEED.contains(&offset) && !CALLER.contains(&offset) {
                        assert!(
                            old_payload[offset] == new_payload[offset],
                            "provider_identity_payload_changed"
                        );
                    }
                }
                assert!(
                    new_payload[SEED] == signing_seed,
                    "provider_identity_seed_mismatch"
                );
                assert_eq!(
                    &new_payload[CALLER],
                    &parse_hex::<32>(&public_key(&caller_seed).unwrap()).unwrap()
                );
                for &purpose in &allowed {
                    let fresh = request(&changed, purpose);
                    let signed = respond(
                        &destination.path(),
                        &new_master,
                        authorize_identity(&changed, &fresh, purposes, caller_seed),
                    )
                    .unwrap();
                    expect_status(fresh, signed, expected);
                    // Replacement does not retire the old independently
                    // selected record, master, caller or response trust.
                    let old = request(&original, purpose);
                    let signed = response(&source, &original, &old).unwrap();
                    expect_status(old, signed, expected);
                }
                let denied = request(&changed, denied);
                assert_eq!(
                    respond(
                        &destination.path(),
                        &new_master,
                        authorize_identity(
                            &changed,
                            &denied,
                            if purposes == NORMAL {
                                "recovery"
                            } else {
                                NORMAL
                            },
                            caller_seed
                        ),
                    )
                    .err(),
                    Some("provider_record_request")
                );
                // Model a caller that did not retain its successful receipt.
                // Confirmation must retain the original encrypted target.
                let confirmed =
                    replace_identity(&source, &original, &destination, &caller_seed, signing_seed)
                        .unwrap();
                assert_eq!(confirmed.record_hash, changed.record_hash);
                assert_eq!(confirmed.provider_public_key, changed.provider_public_key);
                assert_eq!(identity(&source.path()), retained);
                assert_eq!(identity(&destination.path()), target_identity);
                source.assert_only_record();
                destination.assert_only_record();
            }
        }
    }
}

#[test]
fn new_caller_and_provider_trust_reject_previous_identities_and_require_independent_new_selection()
{
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let destination = Directory::new();
    let changed = replace_identity(
        &source,
        &original,
        &destination,
        &NEW_CALLER_SEED,
        NEW_SIGNING_SEED,
    )
    .unwrap();
    let retained = identity(&destination.path());
    let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));
    let fresh = request(&changed, StartupKeyPurpose::Storage);
    assert_eq!(
        respond(
            &destination.path(),
            &new_master,
            authorize_identity(&changed, &fresh, NORMAL, CALLER_SEED),
        )
        .err(),
        Some("provider_record_caller_denied")
    );
    let pending = ProviderCallPlan::from_hex(
        &changed.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &public_key(&NEW_CALLER_SEED).unwrap(),
    )
    .unwrap()
    .challenge(&fresh.encode())
    .unwrap();
    let previous_selection = ProviderCallPolicy::from_hex(
        &original.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&SNAPSHOT_HASH),
        NORMAL,
    )
    .unwrap();
    assert_eq!(
        previous_selection
            .authorize(Zeroizing::new(NEW_CALLER_SEED), pending.challenge())
            .err(),
        Some("provider_call_selection")
    );
    let old_response = respond(
        &source.path(),
        &master(),
        authorize_identity(&original, &fresh, NORMAL, CALLER_SEED),
    )
    .unwrap();
    assert_eq!(
        fresh.accept(old_response).err(),
        Some("startup_provider_signature")
    );
    let previous_trust = request(&original, StartupKeyPurpose::Storage);
    let new_response = respond(
        &destination.path(),
        &new_master,
        authorize_identity(&changed, &previous_trust, NORMAL, NEW_CALLER_SEED),
    )
    .unwrap();
    assert_eq!(
        previous_trust.accept(new_response).err(),
        Some("startup_provider_signature")
    );
    let fresh = request(&changed, StartupKeyPurpose::Storage);
    let signed = respond(
        &destination.path(),
        &new_master,
        authorize_identity(&changed, &fresh, NORMAL, NEW_CALLER_SEED),
    )
    .unwrap();
    accepts_root(fresh, signed);
    assert_eq!(identity(&destination.path()), retained);
    source.assert_only_record();
    destination.assert_only_record();
}

#[test]
fn identity_replacement_rejects_unchanged_and_cross_generation_key_roles_then_fresh_change_recovers()
 {
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let retained = identity(&source.path());
    let destination = Directory::new();
    for (new_master, new_seed, caller, expected) in [
        (
            NEW_MASTER,
            SIGNING_SEED,
            caller_public_key(),
            "provider_record_identity_unchanged",
        ),
        (
            SIGNING_SEED,
            NEW_SIGNING_SEED,
            public_key(&NEW_CALLER_SEED).unwrap(),
            "provider_record_key_reuse",
        ),
        (
            SUPPLIED_ROOT,
            NEW_SIGNING_SEED,
            public_key(&NEW_CALLER_SEED).unwrap(),
            "provider_record_key_reuse",
        ),
        (
            NEW_MASTER,
            MASTER,
            public_key(&NEW_CALLER_SEED).unwrap(),
            "provider_record_key_reuse",
        ),
        (
            NEW_MASTER,
            NEW_MASTER,
            public_key(&NEW_CALLER_SEED).unwrap(),
            "provider_record_key_reuse",
        ),
        (
            NEW_MASTER,
            SUPPLIED_ROOT,
            public_key(&NEW_CALLER_SEED).unwrap(),
            "provider_record_key_reuse",
        ),
        (
            NEW_MASTER,
            NEW_SIGNING_SEED,
            public_key(&SIGNING_SEED).unwrap(),
            "provider_record_key_reuse",
        ),
        (
            NEW_MASTER,
            CALLER_SEED,
            public_key(&NEW_CALLER_SEED).unwrap(),
            "provider_record_key_reuse",
        ),
        (
            NEW_MASTER,
            NEW_SIGNING_SEED,
            public_key(&NEW_SIGNING_SEED).unwrap(),
            "provider_record_key_reuse",
        ),
    ] {
        let plan = ProviderIdentityPlan::from_hex(
            &original.record_hash,
            &encode_hex(&DEPLOYMENT_ID),
            &caller,
        )
        .unwrap();
        assert_eq!(
            plan.store(
                &source.path(),
                &master(),
                &destination.path(),
                Zeroizing::new(new_master),
                Zeroizing::new(new_seed),
            )
            .err(),
            Some(expected)
        );
        assert_eq!(identity(&source.path()), retained);
        assert!(!destination.path().exists());
    }
    let changed = replace_identity(
        &source,
        &original,
        &destination,
        &NEW_CALLER_SEED,
        NEW_SIGNING_SEED,
    )
    .unwrap();
    let fresh = request(&changed, StartupKeyPurpose::Startup);
    let signed = respond(
        &destination.path(),
        &AuthorizationKey::new(Zeroizing::new(NEW_MASTER)),
        authorize_identity(&changed, &fresh, NORMAL, NEW_CALLER_SEED),
    )
    .unwrap();
    accepts_root(fresh, signed);
    assert_eq!(identity(&source.path()), retained);
}

#[test]
fn invalid_identity_selection_and_zero_or_unchanged_keys_fail_without_record_io() {
    let directory = Directory::new();
    let hash = encode_hex(&[11; 32]);
    let deployment = encode_hex(&DEPLOYMENT_ID);
    let caller = public_key(&NEW_CALLER_SEED).unwrap();
    for (selected, deployment, caller, expected) in [
        (
            "00".to_owned(),
            deployment.clone(),
            caller.clone(),
            "invalid_provider_record_hash",
        ),
        (
            encode_hex(&[0; 32]),
            deployment.clone(),
            caller.clone(),
            "invalid_provider_record_hash",
        ),
        (
            hash.clone(),
            encode_hex(&[0; 16]),
            caller.clone(),
            "invalid_provider_record_deployment",
        ),
        (
            hash.clone(),
            deployment.clone(),
            encode_hex(&[0; 32]),
            "invalid_provider_call_key",
        ),
        (
            hash.clone(),
            deployment.clone(),
            caller.to_uppercase(),
            "invalid_provider_call_key",
        ),
    ] {
        assert_eq!(
            ProviderIdentityPlan::from_hex(&selected, &deployment, &caller).err(),
            Some(expected)
        );
    }
    let plan = ProviderIdentityPlan::from_hex(&hash, &deployment, &caller).unwrap();
    let nonexistent = directory.0.join("not-a-directory/source.enc");
    for (old, new, seed, expected) in [
        (
            [0; 32],
            NEW_MASTER,
            NEW_SIGNING_SEED,
            "provider_record_key_invalid",
        ),
        (
            MASTER,
            [0; 32],
            NEW_SIGNING_SEED,
            "provider_record_key_invalid",
        ),
        (MASTER, NEW_MASTER, [0; 32], "provider_record_key_invalid"),
        (
            MASTER,
            MASTER,
            NEW_SIGNING_SEED,
            "provider_record_key_unchanged",
        ),
    ] {
        assert_eq!(
            plan.store(
                &nonexistent,
                &AuthorizationKey::new(Zeroizing::new(old)),
                &directory.path(),
                Zeroizing::new(new),
                Zeroizing::new(seed),
            )
            .err(),
            Some(expected)
        );
        assert!(!directory.path().exists());
    }
}

#[test]
fn wrong_source_pin_deployment_and_master_preserve_the_source_and_do_not_create_a_destination() {
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let retained = identity(&source.path());
    let destination = Directory::new();
    for (hash, deployment, old_master, expected) in [
        (
            encode_hex(&[11; 32]),
            DEPLOYMENT_ID,
            MASTER,
            "provider_record_mismatch",
        ),
        (
            original.record_hash.clone(),
            [20; 16],
            MASTER,
            "provider_record_integrity",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            [44; 32],
            "provider_record_integrity",
        ),
    ] {
        let plan = ProviderIdentityPlan::from_hex(
            &hash,
            &encode_hex(&deployment),
            &public_key(&NEW_CALLER_SEED).unwrap(),
        )
        .unwrap();
        assert_eq!(
            plan.store(
                &source.path(),
                &AuthorizationKey::new(Zeroizing::new(old_master)),
                &destination.path(),
                Zeroizing::new(NEW_MASTER),
                Zeroizing::new(NEW_SIGNING_SEED),
            )
            .err(),
            Some(expected)
        );
        assert_eq!(identity(&source.path()), retained);
        assert!(!destination.path().exists());
    }
    let changed = replace_identity(
        &source,
        &original,
        &destination,
        &NEW_CALLER_SEED,
        NEW_SIGNING_SEED,
    )
    .unwrap();
    let fresh = request(&changed, StartupKeyPurpose::Storage);
    let signed = respond(
        &destination.path(),
        &AuthorizationKey::new(Zeroizing::new(NEW_MASTER)),
        authorize_identity(&changed, &fresh, NORMAL, NEW_CALLER_SEED),
    )
    .unwrap();
    accepts_root(fresh, signed);
}

#[test]
fn busy_alias_and_third_target_refusals_preserve_both_owners_before_a_new_target_recovers() {
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let retained = identity(&source.path());
    let destination = Directory::new();
    let change = identity_plan(&original, &NEW_CALLER_SEED);
    for path in [source.path(), destination.path()] {
        let owner = Target::open(&path, Role::ProviderRecord).unwrap();
        owner.lock().unwrap();
        assert_eq!(
            replace_identity(
                &source,
                &original,
                &destination,
                &NEW_CALLER_SEED,
                NEW_SIGNING_SEED,
            )
            .err(),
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
    assert_eq!(
        change
            .store(
                &source.path(),
                &master(),
                &alias,
                Zeroizing::new(NEW_MASTER),
                Zeroizing::new(NEW_SIGNING_SEED),
            )
            .err(),
        Some("provider_record_invalid_target")
    );
    assert!(!alias.exists());
    symlink(source.path(), destination.path()).unwrap();
    assert_eq!(
        replace_identity(
            &source,
            &original,
            &destination,
            &NEW_CALLER_SEED,
            NEW_SIGNING_SEED,
        )
        .err(),
        Some("provider_record_invalid_target")
    );
    fs::remove_file(destination.path()).unwrap();
    let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));
    let third = ProviderRecordPlan::from_hex(
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&SNAPSHOT_HASH),
        "storage",
        &public_key(&NEW_CALLER_SEED).unwrap(),
    )
    .unwrap()
    .store(
        &destination.path(),
        &new_master,
        Zeroizing::new(NEW_SIGNING_SEED),
        Zeroizing::new(SUPPLIED_ROOT),
    )
    .unwrap();
    let target_retained = identity(&destination.path());
    assert_eq!(
        replace_identity(
            &source,
            &original,
            &destination,
            &NEW_CALLER_SEED,
            NEW_SIGNING_SEED,
        )
        .err(),
        Some("provider_record_exists")
    );
    assert_eq!(identity(&source.path()), retained);
    assert_eq!(identity(&destination.path()), target_retained);
    let fresh = request(&third, StartupKeyPurpose::Storage);
    let signed = respond(
        &destination.path(),
        &new_master,
        authorize_identity(&third, &fresh, "storage", NEW_CALLER_SEED),
    )
    .unwrap();
    accepts_root(fresh, signed);
    let recovered = Directory::new();
    let changed = replace_identity(
        &source,
        &original,
        &recovered,
        &NEW_CALLER_SEED,
        NEW_SIGNING_SEED,
    )
    .unwrap();
    let fresh = request(&changed, StartupKeyPurpose::Storage);
    let signed = respond(
        &recovered.path(),
        &new_master,
        authorize_identity(&changed, &fresh, NORMAL, NEW_CALLER_SEED),
    )
    .unwrap();
    accepts_root(fresh, signed);
    assert_eq!(identity(&source.path()), retained);
    assert_eq!(identity(&destination.path()), target_retained);
    source.assert_only_record();
    destination.assert_only_record();
    recovered.assert_only_record();
}
