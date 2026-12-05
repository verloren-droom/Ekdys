//! Retain a new recovery channel without recreating an unavailable normal source.

use super::*;
use ring::rand::{SecureRandom, SystemRandom};

const BACKUP_ROOT: [u8; 32] = [80; 32];
const NEW_RECOVERY_ROOT: [u8; 32] = [81; 32];

fn rewrap_to(
    source: &Directory,
    hash: &str,
    destination: &Directory,
) -> Result<String, &'static str> {
    rewrap_recovery(
        &source.path(),
        hash,
        &encode_hex(&DEPLOYMENT),
        &destination.path(),
        &AuthorizationKey::new(Zeroizing::new(BACKUP_ROOT)),
        Zeroizing::new(NEW_RECOVERY_ROOT),
    )
}

#[test]
fn retained_backup_recovery_replaces_its_root_after_normal_and_primary_roots_are_lost() {
    let source = Directory::new();
    let primary = Directory::new();
    let backup = Directory::new();
    let replacement = Directory::new();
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
    let source_hash = storage_plan(&state_hash)
        .store(
            &source.path(),
            &normal_owner,
            Zeroizing::new(DATA_KEY),
            Some(Zeroizing::new(STORAGE_KEY)),
        )
        .unwrap();
    let primary_hash = prepare_recovery(
        &source.path(),
        &source_hash,
        &encode_hex(&DEPLOYMENT),
        &primary.path(),
        &normal_owner,
        Zeroizing::new(*primary_root),
    )
    .unwrap();
    let backup_hash = prepare_recovery(
        &source.path(),
        &source_hash,
        &encode_hex(&DEPLOYMENT),
        &backup.path(),
        &normal_owner,
        Zeroizing::new(BACKUP_ROOT),
    )
    .unwrap();
    let primary_before = file_identity(&primary.path());
    let backup_before = file_identity(&backup.path());
    drop(normal_owner);
    normal_root.zeroize();
    primary_root.zeroize();
    assert!(normal_root.iter().all(|byte| *byte == 0));
    assert!(primary_root.iter().all(|byte| *byte == 0));
    drop(normal_root);
    drop(primary_root);
    fs::remove_file(source.path()).unwrap();

    assert_eq!(
        rewrap_recovery(
            &primary.path(),
            &primary_hash,
            &encode_hex(&DEPLOYMENT),
            &replacement.path(),
            &AuthorizationKey::new(Zeroizing::new([0; 32])),
            Zeroizing::new(NEW_RECOVERY_ROOT),
        ),
        Err("startup_credentials_key_invalid")
    );
    assert!(!replacement.path().exists());
    let unavailable_backup = backup.0.join("offline.enc");
    fs::rename(backup.path(), &unavailable_backup).unwrap();
    assert_eq!(
        rewrap_to(&backup, &backup_hash, &replacement),
        Err("startup_credentials_unavailable")
    );
    assert!(!replacement.path().exists());
    // Only the fixture owner makes its retained backup available again.
    fs::rename(unavailable_backup, backup.path()).unwrap();
    let replacement_hash = rewrap_to(&backup, &backup_hash, &replacement).unwrap();
    let replacement_before = file_identity(&replacement.path());
    assert_eq!(
        rewrap_to(&backup, &backup_hash, &replacement).unwrap(),
        replacement_hash
    );
    assert_eq!(file_identity(&replacement.path()), replacement_before);
    let replacement_owner = AuthorizationKey::new(Zeroizing::new(NEW_RECOVERY_ROOT));
    assert_eq!(
        StartupCredentials::load(
            &replacement.path(),
            &replacement_hash,
            &encode_hex(&DEPLOYMENT),
            &replacement_owner,
        )
        .err(),
        Some("startup_credentials_integrity")
    );
    let restored_hash = recover(
        &replacement.path(),
        &replacement_hash,
        &encode_hex(&DEPLOYMENT),
        &restored.path(),
        &replacement_owner,
        Zeroizing::new(REPLACEMENT_KEY),
    )
    .unwrap();
    let (trust, id, selected, authorization, storage) = load_replacement(&restored, &restored_hash)
        .unwrap()
        .into_parts();
    assert_eq!(trust.root(), &SIGNING_ROOT);
    assert_eq!(trust.configuration_hash(), &CONFIGURATION);
    assert_eq!(id, STORE_ID);
    assert_eq!(selected, state_hash);
    assert!(authorization.matches_key(&DATA_KEY));
    let storage = storage.unwrap();
    assert_eq!(storage.reference_hash(), encode_hex(&STORAGE_PIN));
    assert!(
        storage
            .root(&AuthorizationKey::new(Zeroizing::new(REPLACEMENT_KEY)))
            .unwrap()
            .as_ref()
            == STORAGE_KEY.as_slice()
    );
    let owner =
        AuthorizationStateStore::load(&state.path(), &selected, &authorization, &STATE_BINDING)
            .unwrap();
    assert!(owner.state().locked());
    drop(owner);
    assert_eq!(file_identity(&state.path()), state_before);
    assert_eq!(file_identity(&primary.path()), primary_before);
    assert_eq!(file_identity(&backup.path()), backup_before);
    assert_eq!(file_identity(&replacement.path()), replacement_before);
    assert!(!source.path().exists());
    for directory in [&primary, &backup, &replacement, &restored] {
        directory.assert_only_target();
    }
}

#[test]
fn recovery_rewrap_refuses_wrong_authority_aliases_busy_owners_and_third_targets_then_recovers() {
    let source = Directory::new();
    let backup = Directory::new();
    let destination = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let source_hash = store_with_storage(&source, &state_hash);
    let backup_hash = prepare_recovery(
        &source.path(),
        &source_hash,
        &encode_hex(&DEPLOYMENT),
        &backup.path(),
        &wrapping_key(),
        Zeroizing::new(BACKUP_ROOT),
    )
    .unwrap();
    let original = file_identity(&backup.path());
    for (path, hash, deployment, root, replacement_root, error) in [
        (
            backup.path(),
            "invalid".to_owned(),
            DEPLOYMENT,
            BACKUP_ROOT,
            NEW_RECOVERY_ROOT,
            "invalid_startup_credentials_hash",
        ),
        (
            backup.path(),
            backup_hash.clone(),
            [0; 16],
            BACKUP_ROOT,
            NEW_RECOVERY_ROOT,
            "invalid_startup_credentials_deployment",
        ),
        (
            backup.path(),
            "a".repeat(64),
            DEPLOYMENT,
            BACKUP_ROOT,
            NEW_RECOVERY_ROOT,
            "startup_credentials_mismatch",
        ),
        (
            backup.path(),
            backup_hash.clone(),
            DEPLOYMENT,
            [82; 32],
            NEW_RECOVERY_ROOT,
            "startup_credentials_integrity",
        ),
        (
            backup.path(),
            backup_hash.clone(),
            [17; 16],
            BACKUP_ROOT,
            NEW_RECOVERY_ROOT,
            "startup_credentials_integrity",
        ),
        (
            source.path(),
            source_hash,
            DEPLOYMENT,
            [72; 32],
            NEW_RECOVERY_ROOT,
            "startup_credentials_integrity",
        ),
        (
            backup.path(),
            backup_hash.clone(),
            DEPLOYMENT,
            BACKUP_ROOT,
            BACKUP_ROOT,
            "startup_credentials_key_unchanged",
        ),
        (
            backup.path(),
            backup_hash.clone(),
            DEPLOYMENT,
            BACKUP_ROOT,
            DATA_KEY,
            "startup_credentials_key_reuse",
        ),
        (
            backup.path(),
            backup_hash.clone(),
            DEPLOYMENT,
            BACKUP_ROOT,
            STORAGE_KEY,
            "startup_credentials_key_reuse",
        ),
    ] {
        assert_eq!(
            rewrap_recovery(
                &path,
                &hash,
                &encode_hex(&deployment),
                &destination.path(),
                &AuthorizationKey::new(Zeroizing::new(root)),
                Zeroizing::new(replacement_root),
            ),
            Err(error)
        );
        assert!(!destination.path().exists());
        assert_eq!(file_identity(&backup.path()), original);
    }
    for directory in [&backup, &destination] {
        let owner = Target::open(&directory.path(), Role::StartupCredentials).unwrap();
        owner.lock().unwrap();
        assert_eq!(
            rewrap_to(&backup, &backup_hash, &destination),
            Err("startup_credentials_busy")
        );
        assert!(!destination.path().exists());
        drop(owner);
    }
    assert_eq!(
        rewrap_to(&backup, &backup_hash, &backup),
        Err("startup_credentials_invalid_target")
    );
    let alias = destination.0.join("backup-alias");
    symlink(&backup.0, &alias).unwrap();
    assert_eq!(
        rewrap_recovery(
            &backup.path(),
            &backup_hash,
            &encode_hex(&DEPLOYMENT),
            &alias.join("startup.enc"),
            &AuthorizationKey::new(Zeroizing::new(BACKUP_ROOT)),
            Zeroizing::new(NEW_RECOVERY_ROOT),
        ),
        Err("startup_credentials_invalid_target")
    );
    fs::remove_file(alias).unwrap();
    let different = Directory::new();
    let different_hash = store_with_storage(&different, &encode_hex(&[19; 32]));
    prepare_recovery(
        &different.path(),
        &different_hash,
        &encode_hex(&DEPLOYMENT),
        &destination.path(),
        &wrapping_key(),
        Zeroizing::new(NEW_RECOVERY_ROOT),
    )
    .unwrap();
    let third = file_identity(&destination.path());
    assert_eq!(
        rewrap_to(&backup, &backup_hash, &destination),
        Err("startup_credentials_exists")
    );
    assert_eq!(file_identity(&destination.path()), third);
    assert_eq!(file_identity(&backup.path()), original);
    // Only the fixture owner removes the deliberately conflicting target.
    fs::remove_file(destination.path()).unwrap();
    let accepted = rewrap_to(&backup, &backup_hash, &destination).unwrap();
    let installed = file_identity(&destination.path());
    assert_eq!(
        rewrap_to(&backup, &backup_hash, &destination).unwrap(),
        accepted
    );
    assert_eq!(file_identity(&destination.path()), installed);
    assert_eq!(file_identity(&backup.path()), original);
    backup.assert_only_target();
    destination.assert_only_target();
}

#[test]
fn zero_roots_fail_before_path_io_and_authenticated_zero_authorization_is_never_retained() {
    type Transfer = fn(
        &Path,
        &str,
        &str,
        &Path,
        &AuthorizationKey,
        Zeroizing<[u8; 32]>,
    ) -> Result<String, &'static str>;
    let source = Directory::new();
    let destination = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let hash = store_with_storage(&source, &state_hash);
    let original = file_identity(&source.path());
    let absent_source = source.0.join("absent/source.enc");
    let absent_destination = destination.0.join("absent/destination.enc");
    let zero = AuthorizationKey::new(Zeroizing::new([0; 32]));
    for (wrap, authorization) in [(&zero, DATA_KEY), (&wrapping_key(), [0; 32])] {
        assert_eq!(
            plan(&state_hash).store(
                &absent_destination,
                wrap,
                Zeroizing::new(authorization),
                None
            ),
            Err("startup_credentials_key_invalid")
        );
    }
    for operation in [
        rewrap as Transfer,
        prepare_recovery,
        recover,
        rewrap_recovery,
    ] {
        for (wrap, replacement) in [(&zero, REPLACEMENT_KEY), (&wrapping_key(), [0; 32])] {
            assert_eq!(
                operation(
                    &absent_source,
                    &hash,
                    &encode_hex(&DEPLOYMENT),
                    &absent_destination,
                    wrap,
                    Zeroizing::new(replacement)
                ),
                Err("startup_credentials_key_invalid")
            );
        }
    }
    assert_eq!(
        StartupCredentials::load(&absent_source, &hash, &encode_hex(&DEPLOYMENT), &zero).err(),
        Some("startup_credentials_key_invalid")
    );
    assert_eq!(
        update_expectations(
            &absent_source,
            &hash,
            &encode_hex(&DEPLOYMENT),
            &absent_destination,
            StartupExpectations::from_hex(&encode_hex(&CONFIGURATION), &state_hash).unwrap(),
            &zero
        ),
        Err("startup_credentials_key_invalid")
    );
    let mut unlock = storage_unlock(&source, &hash);
    unlock.path = absent_source.clone();
    assert_eq!(
        unlock.root(&zero).err(),
        Some("startup_credentials_key_invalid")
    );
    let publication =
        StartupStoragePublication::new(&hash, &hash, &encode_hex(&DEPLOYMENT)).unwrap();
    assert_eq!(
        publication.publish(
            &absent_source,
            &absent_destination,
            &absent_source,
            &absent_source,
            &absent_source,
            &zero
        ),
        Err("startup_credentials_key_invalid")
    );
    let retirement = StartupSnapshotRetirement::new(
        (&absent_source, &hash),
        (&absent_destination, &"a".repeat(64)),
        (&absent_source, &"b".repeat(64)),
        &encode_hex(&DEPLOYMENT),
    )
    .unwrap();
    for (wrap, replacement) in [(&zero, NEW_RECOVERY_ROOT), (&wrapping_key(), [0; 32])] {
        assert_eq!(
            retirement.retire(
                &absent_source,
                &absent_source,
                &absent_source,
                wrap,
                Zeroizing::new(replacement)
            ),
            Err("startup_credentials_key_invalid")
        );
    }
    assert!(!source.0.join("absent").exists());
    assert!(!destination.0.join("absent").exists());
    let binding = deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap();
    let valid = open(
        std::str::from_utf8(&original.6).unwrap(),
        &wrapping_key(),
        &binding,
        Purpose::Startup,
    )
    .unwrap();
    for purpose in [Purpose::Startup, Purpose::Recovery] {
        // Model a previously accepted zero wrapping key, without weakening any
        // production writer. Both purpose readers now reject this known key.
        let mut plaintext = Zeroizing::new(*valid);
        let mut envelope = [0; ENVELOPE_BYTES];
        zero.seal_payload(purpose.domain(), &binding, &mut *plaintext, &mut envelope)
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        assert_eq!(
            open(&ciphertext, &zero, &binding, purpose).err(),
            Some("startup_credentials_key_invalid")
        );

        let mut plaintext = Zeroizing::new(*valid);
        plaintext[AUTHORIZATION_KEY].fill(0);
        wrapping_key()
            .seal_payload(purpose.domain(), &binding, &mut *plaintext, &mut envelope)
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        destination.write(ciphertext.as_bytes());
        let selected = encode_hex(&credentials_hash(&ciphertext));
        let before = file_identity(&destination.path());
        let error = match purpose {
            Purpose::Startup => load(&destination, &selected).err(),
            Purpose::Recovery => rewrap_recovery(
                &destination.path(),
                &selected,
                &encode_hex(&DEPLOYMENT),
                &source.path(),
                &wrapping_key(),
                Zeroizing::new(NEW_RECOVERY_ROOT),
            )
            .err(),
        };
        assert_eq!(error, Some("startup_credentials_key_invalid"));
        assert_eq!(file_identity(&destination.path()), before);
    }
    assert_eq!(file_identity(&source.path()), original);
    assert!(load(&source, &hash).is_ok());
    source.assert_only_target();
    destination.assert_only_target();
}
