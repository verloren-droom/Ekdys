use super::*;

const REFUSALS: [(ProviderRefusal, u8, &str); 3] = [
    (ProviderRefusal::Locked, 2, "startup_provider_locked"),
    (ProviderRefusal::Missing, 3, "startup_provider_missing"),
    (
        ProviderRefusal::Unavailable,
        4,
        "startup_provider_unavailable",
    ),
];

fn refusal_record(
    directory: &Directory,
    purposes: &str,
    refusal: ProviderRefusal,
) -> ProviderRecordReceipt {
    plan(purposes)
        .store_refusal(
            &directory.path(),
            &master(),
            Zeroizing::new(SIGNING_SEED),
            refusal,
        )
        .unwrap()
}

fn authorized_call(
    receipt: &ProviderRecordReceipt,
    request: &StartupKeyRequest,
    caller_seed: [u8; 32],
    purposes: &str,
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
        &encode_hex(&SNAPSHOT_HASH),
        purposes,
    )
    .unwrap();
    let proof = policy
        .authorize(Zeroizing::new(caller_seed), pending.challenge())
        .unwrap();
    pending.authorize(&proof).unwrap()
}

#[test]
fn selected_refusals_authenticate_each_use_and_ready_selection_requires_an_independent_new_call() {
    for (refusal, status, expected) in REFUSALS {
        for (purposes, allowed) in [
            (
                NORMAL,
                vec![
                    StartupKeyPurpose::Startup,
                    StartupKeyPurpose::Storage,
                    StartupKeyPurpose::StateRecovery,
                    StartupKeyPurpose::Maintenance,
                ],
            ),
            ("recovery", vec![StartupKeyPurpose::Recovery]),
        ] {
            let ready_directory = Directory::new();
            let ready = store(&ready_directory, purposes);
            let directory = Directory::new();
            let receipt = refusal_record(&directory, purposes, refusal);
            let retained = identity(&directory.path());
            assert_eq!(retained.6.len(), 416);
            for purpose in allowed {
                let original = request(&receipt, purpose);
                let signed = respond(
                    &directory.path(),
                    &master(),
                    authorized_call(&receipt, &original, CALLER_SEED, purposes),
                )
                .unwrap();
                assert_eq!(&signed[..8], b"EKDYSKEY");
                assert_eq!(signed[8], purpose as u8);
                assert_eq!(signed[9], status);
                assert_eq!(&signed[10..16], &[0; 6]);
                assert_eq!(&signed[16..32], &DEPLOYMENT_ID);
                assert_eq!(&signed[32..96], &[0; 64]);
                let replay = Zeroizing::new(*signed);
                assert_eq!(original.accept(signed).err(), Some(expected));
                assert_eq!(
                    request(&receipt, purpose).accept(replay).err(),
                    Some("startup_provider_challenge")
                );
            }
            assert_eq!(identity(&directory.path()), retained);
            directory.assert_only_record();

            // Changing selection is explicit. Refusal is not a global root
            // revocation: the original immutable policy remains usable.
            assert_ne!(ready.record_hash, receipt.record_hash);
            let purpose = if purposes == "recovery" {
                StartupKeyPurpose::Recovery
            } else {
                StartupKeyPurpose::Startup
            };
            let fresh = request(&ready, purpose);
            let signed = respond(
                &ready_directory.path(),
                &master(),
                authorized_call(&ready, &fresh, CALLER_SEED, purposes),
            )
            .unwrap();
            accepts_root(fresh, signed);
            assert_eq!(identity(&directory.path()), retained);
            ready_directory.assert_only_record();
        }
    }
}

#[test]
fn refusal_signing_keeps_caller_pin_and_purpose_boundaries_and_unreadable_records_stay_static_errors()
 {
    for (refusal, _, expected) in REFUSALS {
        let directory = Directory::new();
        let receipt = refusal_record(&directory, "storage", refusal);
        let retained = identity(&directory.path());
        let original = request(&receipt, StartupKeyPurpose::Storage);
        assert_eq!(
            respond(
                &directory.path(),
                &master(),
                authorized_call(&receipt, &original, [102; 32], NORMAL),
            )
            .err(),
            Some("provider_record_caller_denied")
        );
        let denied_purpose = request(&receipt, StartupKeyPurpose::Maintenance);
        let wrong_pin = StartupKeyRequest::from_hex(
            StartupKeyPurpose::Storage,
            &encode_hex(&[32; 32]),
            &encode_hex(&DEPLOYMENT_ID),
            StartupProviderTrust::from_hex(&receipt.provider_public_key).unwrap(),
        )
        .unwrap();
        for denied in [denied_purpose, wrong_pin] {
            assert_eq!(
                response(&directory, &receipt, &denied).err(),
                Some("provider_record_request")
            );
        }
        let missing = Directory::new();
        for (path, supplied_master, error) in [
            (
                directory.path(),
                AuthorizationKey::new(Zeroizing::new([44; 32])),
                "provider_record_integrity",
            ),
            (
                directory.path(),
                AuthorizationKey::new(Zeroizing::new([0; 32])),
                "provider_record_key_invalid",
            ),
            (missing.path(), master(), "provider_record_unavailable"),
        ] {
            assert_eq!(
                respond(
                    &path,
                    &supplied_master,
                    authorized_call(&receipt, &original, CALLER_SEED, NORMAL),
                )
                .err(),
                Some(error)
            );
        }
        assert!(!missing.path().exists());
        assert_eq!(identity(&directory.path()), retained);
        let signed = respond(
            &directory.path(),
            &master(),
            authorized_call(&receipt, &original, CALLER_SEED, NORMAL),
        )
        .unwrap();
        assert_eq!(original.accept(signed).err(), Some(expected));
        directory.assert_only_record();
    }
}

#[test]
fn refusal_confirmation_and_rewrap_preserve_exact_policy_and_never_overwrite_another_state() {
    for (refusal, status, expected) in REFUSALS {
        let source = Directory::new();
        let receipt = refusal_record(&source, NORMAL, refusal);
        let retained = identity(&source.path());
        let confirmed = refusal_record(&source, NORMAL, refusal);
        assert_eq!(confirmed.record_hash, receipt.record_hash);
        assert_eq!(confirmed.provider_public_key, receipt.provider_public_key);
        for (other, _, _) in REFUSALS {
            if other != refusal {
                assert_eq!(
                    plan(NORMAL)
                        .store_refusal(
                            &source.path(),
                            &master(),
                            Zeroizing::new(SIGNING_SEED),
                            other,
                        )
                        .err(),
                    Some("provider_record_exists")
                );
            }
        }
        assert_eq!(
            plan(NORMAL)
                .store(
                    &source.path(),
                    &master(),
                    Zeroizing::new(SIGNING_SEED),
                    Zeroizing::new(SUPPLIED_ROOT),
                )
                .err(),
            Some("provider_record_exists")
        );
        let ready_directory = Directory::new();
        let _ready = store(&ready_directory, NORMAL);
        let ready_retained = identity(&ready_directory.path());
        assert_eq!(
            plan(NORMAL)
                .store_refusal(
                    &ready_directory.path(),
                    &master(),
                    Zeroizing::new(SIGNING_SEED),
                    refusal,
                )
                .err(),
            Some("provider_record_exists")
        );
        assert_eq!(identity(&ready_directory.path()), ready_retained);

        let destination = Directory::new();
        assert_eq!(
            rewrap(
                &source.path(),
                &receipt.record_hash,
                &encode_hex(&DEPLOYMENT_ID),
                &master(),
                &destination.path(),
                Zeroizing::new(SIGNING_SEED),
            )
            .err(),
            Some("provider_record_key_reuse")
        );
        assert!(!destination.path().exists());
        let wrapped = rewrap_record(&source, &receipt, &destination).unwrap();
        let wrapped_retained = identity(&destination.path());
        let confirmed = rewrap_record(&source, &receipt, &destination).unwrap();
        assert_eq!(confirmed.record_hash, wrapped.record_hash);
        assert_eq!(wrapped.provider_public_key, receipt.provider_public_key);
        assert_ne!(wrapped.record_hash, receipt.record_hash);
        let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));
        let authenticated = open(
            std::str::from_utf8(&wrapped_retained.6).unwrap(),
            &new_master,
            &bind_deployment(&DEPLOYMENT_ID),
        )
        .unwrap();
        assert_eq!(authenticated[49], status);
        assert_eq!(&authenticated[96..128], &[0; 32]);
        assert_eq!(
            &authenticated[128..160],
            &parse_hex::<32>(&caller_public_key()).unwrap()
        );
        let original = request(&receipt, StartupKeyPurpose::Storage);
        assert_eq!(
            respond(
                &destination.path(),
                &new_master,
                authorized_call(&wrapped, &original, [102; 32], NORMAL),
            )
            .err(),
            Some("provider_record_caller_denied")
        );
        let signed = respond(
            &destination.path(),
            &new_master,
            authorized_call(&wrapped, &original, CALLER_SEED, NORMAL),
        )
        .unwrap();
        assert_eq!(original.accept(signed).err(), Some(expected));
        let old = request(&receipt, StartupKeyPurpose::Storage);
        assert_eq!(
            response(&source, &receipt, &old)
                .and_then(|signed| old.accept(signed))
                .err(),
            Some(expected)
        );
        assert_eq!(identity(&source.path()), retained);
        assert_eq!(identity(&destination.path()), wrapped_retained);
        source.assert_only_record();
        destination.assert_only_record();
    }
}

#[test]
fn authenticated_refusal_payloads_reject_noncanonical_roots_status_and_keys_then_valid_calls_recover()
 {
    for (refusal, _, expected) in REFUSALS {
        let directory = Directory::new();
        let receipt = refusal_record(&directory, NORMAL, refusal);
        let original = fs::read(directory.path()).unwrap();
        let plaintext = open(
            std::str::from_utf8(&original).unwrap(),
            &master(),
            &bind_deployment(&DEPLOYMENT_ID),
        )
        .unwrap();
        let query = request(&receipt, StartupKeyPurpose::Startup);
        for (range, value, expected_error) in [
            (ROOT, SUPPLIED_ROOT, "invalid_provider_record"),
            (SEED, [0; 32], "provider_record_key_invalid"),
            (SEED, MASTER, "provider_record_key_reuse"),
            (
                CALLER,
                parse_hex::<32>(&public_key(&SIGNING_SEED).unwrap()).unwrap(),
                "provider_record_key_reuse",
            ),
        ] {
            let mut changed = Zeroizing::new([0; PLAINTEXT_BYTES]);
            changed.copy_from_slice(&plaintext[..PLAINTEXT_BYTES]);
            changed[range].copy_from_slice(&value);
            authenticated_refusal(&directory, &query, changed, expected_error);
        }
        for (offset, value) in [(49, 0), (49, 5), (49, 255), (50, 1), (63, 1)] {
            let mut changed = Zeroizing::new([0; PLAINTEXT_BYTES]);
            changed.copy_from_slice(&plaintext[..PLAINTEXT_BYTES]);
            changed[offset] = value;
            authenticated_refusal(&directory, &query, changed, "invalid_provider_record");
        }
        directory.write_ciphertext(&original);
        let restored = identity(&directory.path());
        let signed = respond(
            &directory.path(),
            &master(),
            authorized_call(&receipt, &query, CALLER_SEED, NORMAL),
        )
        .unwrap();
        assert_eq!(query.accept(signed).err(), Some(expected));
        assert_eq!(identity(&directory.path()), restored);
        directory.assert_only_record();
    }
}

#[test]
fn refusal_status_and_key_roles_fail_before_any_file_is_created() {
    for (name, expected) in [
        ("locked", ProviderRefusal::Locked),
        ("missing", ProviderRefusal::Missing),
        ("unavailable", ProviderRefusal::Unavailable),
    ] {
        assert_eq!(ProviderRefusal::parse(name), Ok(expected));
    }
    for name in ["", "ready", "Locked", " locked", "missing ", "2", "all"] {
        assert_eq!(
            ProviderRefusal::parse(name),
            Err("invalid_provider_record_status")
        );
    }
    let directory = Directory::new();
    for (master_bytes, seed, expected) in [
        ([0; 32], SIGNING_SEED, "provider_record_key_invalid"),
        (MASTER, [0; 32], "provider_record_key_invalid"),
        (MASTER, MASTER, "provider_record_key_reuse"),
    ] {
        assert_eq!(
            plan(NORMAL)
                .store_refusal(
                    &directory.path(),
                    &AuthorizationKey::new(Zeroizing::new(master_bytes)),
                    Zeroizing::new(seed),
                    ProviderRefusal::Locked,
                )
                .err(),
            Some(expected)
        );
        assert!(!directory.path().exists());
    }
    let reused = ProviderRecordPlan::from_hex(
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&SNAPSHOT_HASH),
        NORMAL,
        &public_key(&SIGNING_SEED).unwrap(),
    )
    .unwrap();
    assert_eq!(
        reused
            .store_refusal(
                &directory.path(),
                &master(),
                Zeroizing::new(SIGNING_SEED),
                ProviderRefusal::Locked,
            )
            .err(),
        Some("provider_record_key_reuse")
    );
    assert!(!directory.path().exists());
    let receipt = refusal_record(&directory, NORMAL, ProviderRefusal::Locked);
    let fresh = request(&receipt, StartupKeyPurpose::Startup);
    let signed = response(&directory, &receipt, &fresh).unwrap();
    assert_eq!(fresh.accept(signed).err(), Some("startup_provider_locked"));
    directory.assert_only_record();
}
