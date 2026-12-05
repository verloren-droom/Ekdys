use super::*;
use ring::rand::{SecureRandom, SystemRandom};

fn verify(directory: &Directory, hash: &str) -> Result<(), &'static str> {
    verify_recovery(
        &directory.path(),
        hash,
        &encode_hex(&DEPLOYMENT),
        &AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT)),
    )
}

#[test]
fn backup_recipient_confirms_then_recovers_after_normal_and_primary_sources_are_lost() {
    let normal = Directory::new();
    let primary = Directory::new();
    let backup = Directory::new();
    let restored = Directory::new();
    let state = Directory::new();
    let state_hash = AuthorizationStateStore::initialize(
        &state.path(),
        &AuthorizationKey::new(Zeroizing::new(DATA_KEY)),
        &STATE_BINDING,
    )
    .unwrap();
    let state_before = file_identity(&state.path());
    let mut normal_root = Zeroizing::new([0; 32]);
    let mut primary_root = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(normal_root.as_mut()).unwrap();
    SystemRandom::new().fill(primary_root.as_mut()).unwrap();
    let normal_owner = AuthorizationKey::new(Zeroizing::new(*normal_root));
    let normal_hash = storage_plan(&state_hash)
        .store(
            &normal.path(),
            &normal_owner,
            Zeroizing::new(DATA_KEY),
            Some(Zeroizing::new(STORAGE_KEY)),
        )
        .unwrap();
    prepare_recovery(
        &normal.path(),
        &normal_hash,
        &encode_hex(&DEPLOYMENT),
        &primary.path(),
        &normal_owner,
        Zeroizing::new(*primary_root),
    )
    .unwrap();
    let backup_hash = prepare_recovery(
        &normal.path(),
        &normal_hash,
        &encode_hex(&DEPLOYMENT),
        &backup.path(),
        &normal_owner,
        Zeroizing::new(RECOVERY_ROOT),
    )
    .unwrap();
    let retained = file_identity(&backup.path());
    drop(normal_owner);
    normal_root.zeroize();
    primary_root.zeroize();
    assert!(normal_root.iter().all(|byte| *byte == 0));
    assert!(primary_root.iter().all(|byte| *byte == 0));
    drop(normal_root);
    drop(primary_root);
    fs::remove_file(normal.path()).unwrap();
    fs::remove_file(primary.path()).unwrap();

    // The recipient retains only its independently selected backup and root.
    // Confirmation creates no normal snapshot and grants no current authority.
    assert_eq!(verify(&backup, &backup_hash), Ok(()));
    assert_eq!(verify(&backup, &backup_hash), Ok(()));
    assert_eq!(file_identity(&backup.path()), retained);
    assert!(!restored.path().exists());
    assert_eq!(file_identity(&state.path()), state_before);
    let restored_hash = recover_to(&backup, &backup_hash, &restored).unwrap();
    let restored_before = file_identity(&restored.path());
    let (trust, state_id, selected, authorization, storage) =
        load_replacement(&restored, &restored_hash)
            .unwrap()
            .into_parts();
    assert_eq!(trust.root(), &SIGNING_ROOT);
    assert_eq!(trust.configuration_hash(), &CONFIGURATION);
    assert_eq!(state_id, STORE_ID);
    assert_eq!(selected, state_hash);
    assert!(authorization.matches_key(&DATA_KEY));
    let storage = storage.unwrap();
    assert_eq!(storage.reference_hash(), encode_hex(&STORAGE_PIN));
    assert!(
        storage
            .root(&AuthorizationKey::new(Zeroizing::new(REPLACEMENT_KEY)))
            .unwrap()
            .as_ref()
            == STORAGE_KEY.as_slice(),
        "recovery_storage_root_changed"
    );
    let state_owner =
        AuthorizationStateStore::load(&state.path(), &selected, &authorization, &STATE_BINDING)
            .unwrap();
    assert!(state_owner.state().locked());
    drop(state_owner);
    assert_eq!(verify(&backup, &backup_hash), Ok(()));
    assert_eq!(file_identity(&backup.path()), retained);
    assert_eq!(file_identity(&restored.path()), restored_before);
    assert_eq!(file_identity(&state.path()), state_before);
    assert!(!normal.path().exists() && !primary.path().exists());
    backup.assert_only_target();
    restored.assert_only_target();
    state.assert_only_target();
    assert_eq!(fs::read_dir(&normal.0).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&primary.0).unwrap().count(), 0);
}

#[test]
fn wrong_selection_purpose_key_and_corruption_never_confirm_then_original_backup_recovers() {
    let normal = Directory::new();
    let backup = Directory::new();
    let hash = store_with_storage(&normal, &encode_hex(&[16; 32]));
    let backup_hash = prepare_recovery_to(&normal, &hash, &backup).unwrap();
    let normal_before = file_identity(&normal.path());
    let retained = file_identity(&backup.path());
    for (path, selected, deployment, root, expected) in [
        (
            normal.path(),
            hash,
            DEPLOYMENT,
            [72; 32],
            "startup_credentials_integrity",
        ),
        (
            backup.path(),
            "a".repeat(64),
            DEPLOYMENT,
            RECOVERY_ROOT,
            "startup_credentials_mismatch",
        ),
        (
            backup.path(),
            backup_hash.clone(),
            [17; 16],
            RECOVERY_ROOT,
            "startup_credentials_integrity",
        ),
        (
            backup.path(),
            backup_hash.clone(),
            DEPLOYMENT,
            [80; 32],
            "startup_credentials_integrity",
        ),
    ] {
        assert_eq!(
            verify_recovery(
                &path,
                &selected,
                &encode_hex(&deployment),
                &AuthorizationKey::new(Zeroizing::new(root))
            ),
            Err(expected)
        );
        assert_eq!(file_identity(&normal.path()), normal_before);
        assert_eq!(file_identity(&backup.path()), retained);
    }
    let mut damaged = retained.6.clone();
    damaged[CIPHERTEXT_CHARS - 1] = if damaged[CIPHERTEXT_CHARS - 1] == b'0' {
        b'1'
    } else {
        b'0'
    };
    backup.write(&damaged);
    let damaged_before = file_identity(&backup.path());
    assert_eq!(
        verify(&backup, &backup_hash),
        Err("startup_credentials_mismatch")
    );
    let damaged_hash = encode_hex(&credentials_hash(std::str::from_utf8(&damaged).unwrap()));
    assert_eq!(
        verify(&backup, &damaged_hash),
        Err("startup_credentials_integrity")
    );
    assert_eq!(file_identity(&backup.path()), damaged_before);
    backup.write(&retained.6);
    let restored_before = file_identity(&backup.path());
    assert_eq!(verify(&backup, &backup_hash), Ok(()));
    assert_eq!(file_identity(&backup.path()), restored_before);
    normal.assert_only_target();
    backup.assert_only_target();
}

#[test]
fn public_reference_and_zero_key_fail_before_path_io_and_private_owner_refusals_do_not_rewrite() {
    let directory = Directory::new();
    let missing = directory.0.join("absent/backup.enc");
    let hash = encode_hex(&[21; 32]);
    for (hash, deployment, root, expected) in [
        (
            "00".to_owned(),
            encode_hex(&DEPLOYMENT),
            RECOVERY_ROOT,
            "invalid_startup_credentials_hash",
        ),
        (
            "aB".repeat(32),
            encode_hex(&DEPLOYMENT),
            RECOVERY_ROOT,
            "invalid_startup_credentials_hash",
        ),
        (
            hash.clone(),
            encode_hex(&[0; 16]),
            RECOVERY_ROOT,
            "invalid_startup_credentials_deployment",
        ),
        (
            hash.clone(),
            "00".to_owned(),
            RECOVERY_ROOT,
            "invalid_startup_credentials_deployment",
        ),
        (
            hash,
            encode_hex(&DEPLOYMENT),
            [0; 32],
            "startup_credentials_key_invalid",
        ),
    ] {
        assert_eq!(
            verify_recovery(
                &missing,
                &hash,
                &deployment,
                &AuthorizationKey::new(Zeroizing::new(root))
            ),
            Err(expected)
        );
        assert!(!directory.0.join("absent").exists());
    }
    let normal = Directory::new();
    let source_hash = store(&normal, &encode_hex(&[16; 32]));
    let backup_hash = prepare_recovery_to(&normal, &source_hash, &directory).unwrap();
    let retained = file_identity(&directory.path());
    let owner = Target::open(&directory.path(), Role::StartupCredentials).unwrap();
    owner.lock().unwrap();
    assert_eq!(
        verify(&directory, &backup_hash),
        Err("startup_credentials_busy")
    );
    assert_eq!(file_identity(&directory.path()), retained);
    drop(owner);
    fs::set_permissions(directory.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        verify(&directory, &backup_hash),
        Err("startup_credentials_permissions")
    );
    fs::set_permissions(directory.path(), Permissions::from_mode(0o600)).unwrap();
    let link = directory.0.join("linked.enc");
    fs::hard_link(directory.path(), &link).unwrap();
    assert_eq!(
        verify(&directory, &backup_hash),
        Err("startup_credentials_invalid_target")
    );
    fs::remove_file(&link).unwrap();
    symlink(directory.path(), &link).unwrap();
    assert_eq!(
        verify_recovery(
            &link,
            &backup_hash,
            &encode_hex(&DEPLOYMENT),
            &AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT))
        ),
        Err("startup_credentials_invalid_target")
    );
    fs::remove_file(link).unwrap();
    let parent_alias = normal.0.join("backup-alias");
    symlink(&directory.0, &parent_alias).unwrap();
    assert_eq!(
        verify_recovery(
            &parent_alias.join("startup.enc"),
            &backup_hash,
            &encode_hex(&DEPLOYMENT),
            &AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT))
        ),
        Err("startup_credentials_invalid_target")
    );
    fs::remove_file(parent_alias).unwrap();
    assert_eq!(file_identity(&directory.path()), retained);
    assert_eq!(verify(&directory, &backup_hash), Ok(()));
    assert_eq!(file_identity(&directory.path()), retained);
    directory.assert_only_target();
    normal.assert_only_target();
}

#[test]
fn authenticated_invalid_key_roles_and_storage_policy_never_count_as_a_valid_recovery() {
    let normal = Directory::new();
    let backup = Directory::new();
    let hash = store_with_storage(&normal, &encode_hex(&[16; 32]));
    let backup_hash = prepare_recovery_to(&normal, &hash, &backup).unwrap();
    let original = file_identity(&backup.path());
    let recovery_owner = AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT));
    let binding = deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap();
    let original_payload = open(
        std::str::from_utf8(&original.6).unwrap(),
        &recovery_owner,
        &binding,
        Purpose::Recovery,
    )
    .unwrap();
    for (field, value, expected) in [
        (
            AUTHORIZATION_KEY,
            [0; 32],
            "startup_credentials_key_invalid",
        ),
        (
            AUTHORIZATION_KEY,
            RECOVERY_ROOT,
            "startup_credentials_key_reuse",
        ),
        (STORAGE_ROOT, RECOVERY_ROOT, "startup_credentials_key_reuse"),
        (STORAGE_ROOT, DATA_KEY, "startup_credentials_key_reuse"),
        (
            STORAGE_REFERENCE,
            [0; 32],
            "invalid_startup_credentials_storage",
        ),
    ] {
        let mut plaintext = Zeroizing::new(*original_payload);
        plaintext[field].copy_from_slice(&value);
        let mut envelope = [0; ENVELOPE_BYTES];
        recovery_owner
            .seal_payload(RECOVERY_DOMAIN, &binding, &mut *plaintext, &mut envelope)
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        backup.write(ciphertext.as_bytes());
        let selected = encode_hex(&credentials_hash(&ciphertext));
        let before = file_identity(&backup.path());
        assert_eq!(verify(&backup, &selected), Err(expected));
        assert_eq!(file_identity(&backup.path()), before);
        backup.assert_only_target();
    }
    backup.write(&original.6);
    let before = file_identity(&backup.path());
    assert_eq!(verify(&backup, &backup_hash), Ok(()));
    assert_eq!(file_identity(&backup.path()), before);
}
