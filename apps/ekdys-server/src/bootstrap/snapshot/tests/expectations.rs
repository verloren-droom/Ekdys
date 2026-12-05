//! Updating independently selected expectations keeps all protected key roles
//! inside the existing authenticated snapshot and immutable file owners.

use super::*;

fn update(
    source: &Directory,
    expected_hash: &str,
    destination: &Directory,
    configuration_hash: &[u8; 32],
    state_hash: &[u8; 32],
) -> Result<String, &'static str> {
    update_expectations(
        &source.path(),
        expected_hash,
        &encode_hex(&DEPLOYMENT),
        &destination.path(),
        StartupExpectations::from_hex(&encode_hex(configuration_hash), &encode_hex(state_hash))?,
        &wrapping_key(),
    )
}

#[test]
fn expectation_updates_preserve_keys_and_storage_when_either_or_both_selections_change() {
    let source = Directory::new();
    let state_hash = [16; 32];
    let hash = store_with_storage(&source, &encode_hex(&state_hash));
    let original = file_identity(&source.path());
    for (configuration, state) in [
        (CONFIGURATION, [17; 32]),
        ([18; 32], state_hash),
        ([18; 32], [17; 32]),
        (CONFIGURATION, state_hash),
    ] {
        let destination = Directory::new();
        let updated = update(&source, &hash, &destination, &configuration, &state).unwrap();
        let retained = file_identity(&destination.path());
        assert_eq!(retained.6.len(), CIPHERTEXT_CHARS);
        assert_eq!(retained.4 & 0o777, 0o600);
        assert_eq!(retained.5, 1);
        let (trust, state_id, selected, authorization, storage) =
            load(&destination, &updated).unwrap().into_parts();
        assert_eq!(trust.root(), &SIGNING_ROOT);
        assert_eq!(trust.configuration_hash(), &configuration);
        assert_eq!(state_id, STORE_ID);
        assert_eq!(selected, encode_hex(&state));
        assert!(authorization.matches_key(&DATA_KEY));
        let unlock = storage.unwrap();
        assert_eq!(unlock.reference_hash(), encode_hex(&STORAGE_PIN));
        assert!(unlock.root(&wrapping_key()).unwrap().as_ref() == STORAGE_KEY.as_slice());
        assert_eq!(
            update(&source, &hash, &destination, &configuration, &state).unwrap(),
            updated
        );
        assert_eq!(file_identity(&destination.path()), retained);
        assert_eq!(file_identity(&source.path()), original);
        let ciphertext = std::str::from_utf8(&retained.6).unwrap();
        for key in [&DATA_KEY, &STORAGE_KEY, &[72; 32]] {
            assert!(
                !ciphertext.contains(&encode_hex(key)),
                "updated_startup_key_visible"
            );
        }
        destination.assert_only_target();
    }
    assert!(
        storage_unlock(&source, &hash)
            .root(&wrapping_key())
            .unwrap()
            .as_ref()
            == STORAGE_KEY.as_slice()
    );
    assert_eq!(file_identity(&source.path()), original);
    source.assert_only_target();
}

#[test]
fn expectation_updates_reject_wrong_sources_and_recovery_purpose_before_installation() {
    let source = Directory::new();
    let destination = Directory::new();
    let recovery = Directory::new();
    let state_hash = [16; 32];
    let hash = store_with_storage(&source, &encode_hex(&state_hash));
    let original = file_identity(&source.path());
    for (configuration, state, error) in [
        (
            "BAD".to_owned(),
            encode_hex(&state_hash),
            "invalid_configuration_hash",
        ),
        (
            encode_hex(&CONFIGURATION),
            "BAD".to_owned(),
            "invalid_authorization_state_hash",
        ),
    ] {
        assert_eq!(
            StartupExpectations::from_hex(&configuration, &state).err(),
            Some(error)
        );
        assert!(!destination.path().exists());
    }
    for (expected, deployment, key, error) in [
        (
            "a".repeat(64),
            encode_hex(&DEPLOYMENT),
            [73; 32],
            "startup_credentials_mismatch",
        ),
        (
            hash.clone(),
            encode_hex(&DEPLOYMENT),
            [73; 32],
            "startup_credentials_integrity",
        ),
        (
            hash.clone(),
            encode_hex(&[17; 16]),
            [72; 32],
            "startup_credentials_integrity",
        ),
    ] {
        assert_eq!(
            update_expectations(
                &source.path(),
                &expected,
                &deployment,
                &destination.path(),
                StartupExpectations::from_hex(&encode_hex(&CONFIGURATION), &encode_hex(&[17; 32]))
                    .unwrap(),
                &AuthorizationKey::new(Zeroizing::new(key)),
            ),
            Err(error)
        );
        assert!(!destination.path().exists());
        assert_eq!(file_identity(&source.path()), original);
    }
    let recovery_hash = prepare_recovery_to(&source, &hash, &recovery).unwrap();
    let retained_recovery = file_identity(&recovery.path());
    assert_eq!(
        update_expectations(
            &recovery.path(),
            &recovery_hash,
            &encode_hex(&DEPLOYMENT),
            &destination.path(),
            StartupExpectations::from_hex(&encode_hex(&CONFIGURATION), &encode_hex(&[17; 32]))
                .unwrap(),
            &AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT)),
        ),
        Err("startup_credentials_integrity")
    );
    assert!(!destination.path().exists());
    assert_eq!(file_identity(&recovery.path()), retained_recovery);

    let binding = deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap();
    let plaintext = open(
        std::str::from_utf8(&original.6).unwrap(),
        &wrapping_key(),
        &binding,
        Purpose::Startup,
    )
    .unwrap();
    for self_wrapped in [false, true] {
        let mut changed = Zeroizing::new(*plaintext);
        if self_wrapped {
            changed[AUTHORIZATION_KEY].fill(72);
        } else {
            changed[PADDING.start] = 1;
        }
        let mut envelope = [0; ENVELOPE_BYTES];
        wrapping_key()
            .seal_payload(STARTUP_DOMAIN, &binding, &mut *changed, &mut envelope)
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        source.write(ciphertext.as_bytes());
        let malformed = file_identity(&source.path());
        assert_eq!(
            update(
                &source,
                &encode_hex(&credentials_hash(&ciphertext)),
                &destination,
                &CONFIGURATION,
                &[17; 32],
            ),
            Err(if self_wrapped {
                "startup_credentials_key_reuse"
            } else {
                "invalid_startup_credentials"
            })
        );
        assert!(!destination.path().exists());
        assert_eq!(file_identity(&source.path()), malformed);
    }
    source.write(&original.6);
    let restored = file_identity(&source.path());
    let updated = update(&source, &hash, &destination, &CONFIGURATION, &[17; 32]).unwrap();
    assert_eq!(
        load(&destination, &updated).unwrap().into_parts().2,
        encode_hex(&[17; 32])
    );
    assert_eq!(file_identity(&source.path()), restored);
    source.assert_only_target();
    recovery.assert_only_target();
    destination.assert_only_target();
}

#[test]
fn expectation_updates_keep_both_owners_intact_across_busy_alias_and_third_target_refusals() {
    let source = Directory::new();
    let destination = Directory::new();
    let hash = store_with_storage(&source, &encode_hex(&[16; 32]));
    let original = file_identity(&source.path());
    for directory in [&source, &destination] {
        let owner = Target::open(&directory.path(), Role::StartupCredentials).unwrap();
        owner.lock().unwrap();
        assert_eq!(
            update(&source, &hash, &destination, &CONFIGURATION, &[17; 32]),
            Err("startup_credentials_busy")
        );
        assert!(!destination.path().exists());
        assert_eq!(file_identity(&source.path()), original);
        drop(owner);
    }
    assert_eq!(
        update(&source, &hash, &source, &CONFIGURATION, &[17; 32]),
        Err("startup_credentials_invalid_target")
    );
    let alias = destination.0.join("source-alias");
    symlink(&source.0, &alias).unwrap();
    assert_eq!(
        update_expectations(
            &source.path(),
            &hash,
            &encode_hex(&DEPLOYMENT),
            &alias.join("startup.enc"),
            StartupExpectations::from_hex(&encode_hex(&CONFIGURATION), &encode_hex(&[17; 32]))
                .unwrap(),
            &wrapping_key(),
        ),
        Err("startup_credentials_invalid_target")
    );
    fs::remove_file(alias).unwrap();

    let third_hash = store_with_storage(&destination, &encode_hex(&[19; 32]));
    let third = file_identity(&destination.path());
    assert_eq!(
        update(&source, &hash, &destination, &CONFIGURATION, &[17; 32]),
        Err("startup_credentials_exists")
    );
    assert_eq!(file_identity(&source.path()), original);
    assert_eq!(file_identity(&destination.path()), third);
    assert_eq!(
        load(&destination, &third_hash).unwrap().into_parts().2,
        encode_hex(&[19; 32])
    );
    fs::set_permissions(destination.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        update(&source, &hash, &destination, &CONFIGURATION, &[17; 32]),
        Err("startup_credentials_permissions")
    );
    fs::set_permissions(destination.path(), Permissions::from_mode(0o600)).unwrap();
    assert_eq!(file_identity(&destination.path()), third);
    // The fixture owner explicitly removes its conflicting target; the update
    // itself never compensates, chooses a different name or overwrites it.
    fs::remove_file(destination.path()).unwrap();
    let updated = update(&source, &hash, &destination, &CONFIGURATION, &[17; 32]).unwrap();
    assert_eq!(
        load(&destination, &updated).unwrap().into_parts().2,
        encode_hex(&[17; 32])
    );
    let retained = file_identity(&destination.path());
    assert_eq!(
        update(&source, &hash, &destination, &[18; 32], &[17; 32]),
        Err("startup_credentials_exists")
    );
    assert_eq!(file_identity(&destination.path()), retained);
    assert_eq!(file_identity(&source.path()), original);
    source.assert_only_target();
    destination.assert_only_target();
}
