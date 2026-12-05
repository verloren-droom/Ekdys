use super::*;

#[test]
fn archive_transfer_retains_exact_history_then_releases_source_and_confirms_both_recovery_stages() {
    let current = Directory::new();
    let source = Directory::new();
    let destination = Directory::new();
    let (key, _, mut store) = current.initialize();
    let unlock = store.prepare(false, &key).unwrap();
    store.commit(&unlock, &key).unwrap();
    let permission = PermissionKey([8; 32]);
    let allow = store.prepare_permission(permission, true, &key).unwrap();
    store.commit(&allow, &key).unwrap();
    let archived = store.archive(&key, &source.path()).unwrap();
    let saved = file_identity(&source.path());
    // A later denial stays current: transfer identifies the independently
    // selected earlier ciphertext, not the current decision or revision.
    let deny = store.prepare_permission(permission, false, &key).unwrap();
    store.commit(&deny, &key).unwrap();
    let before = file_identity(&current.path());
    let current_hash = store.expected_hash();
    let transferred = store
        .transfer_archive(&key, archived.hash(), &source.path(), &destination.path())
        .unwrap();
    assert_eq!(transferred.revision(), archived.revision());
    assert_eq!(transferred.count(), archived.count());
    assert_eq!(transferred.hash(), archived.hash());
    assert!(!source.path().exists());
    assert_eq!(fs::read(destination.path()).unwrap(), saved.4);
    assert_eq!(
        fs::metadata(destination.path()).unwrap().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::metadata(destination.path()).unwrap().nlink(), 1);
    let retained = file_identity(&destination.path());
    // Already-retained and already-released are the two possible interruption
    // stages. Explicit confirmation never rewrites the exact destination.
    source.write(&saved.4);
    store
        .transfer_archive(&key, archived.hash(), &source.path(), &destination.path())
        .unwrap();
    assert!(!source.path().exists());
    assert_eq!(file_identity(&destination.path()), retained);
    let repeated = store
        .transfer_archive(&key, archived.hash(), &source.path(), &destination.path())
        .unwrap();
    assert_eq!(repeated.hash(), archived.hash());
    assert_eq!(file_identity(&destination.path()), retained);
    assert_eq!(file_identity(&current.path()), before);
    assert_eq!(store.expected_hash(), current_hash);
    assert_eq!(store.state().revision(), 4);
    assert_eq!(store.state().decision(permission), Some(false));
    assert!(!store.state().locked());
    let next = store.prepare(true, &key).unwrap();
    store.commit(&next, &key).unwrap();
    assert!(store.state().locked());
    assert_eq!(store.state().decision(permission), Some(false));
    assert_eq!(file_identity(&destination.path()), retained);
    current.assert_only_target();
    destination.assert_only_target();
    assert_eq!(fs::read_dir(&source.0).unwrap().count(), 0);
}

#[test]
fn archive_transfer_refuses_wrong_material_and_missing_copies_then_recovers_without_adopting_a_third_source()
 {
    let current = Directory::new();
    let source = Directory::new();
    let destination = Directory::new();
    let (key, _, mut store) = current.initialize();
    let unlock = store.prepare(false, &key).unwrap();
    store.commit(&unlock, &key).unwrap();
    let archive = store.archive(&key, &source.path()).unwrap();
    let saved = file_identity(&source.path());
    let before = file_identity(&current.path());
    for expected in ["malformed".to_owned(), "a".repeat(64)] {
        assert_eq!(
            store
                .transfer_archive(&key, &expected, &source.path(), &destination.path())
                .err(),
            Some(if expected == "malformed" {
                "invalid_authorization_state_hash"
            } else {
                "authorization_state_mismatch"
            })
        );
        assert!(!destination.path().exists());
        assert_eq!(file_identity(&source.path()), saved);
    }
    for (wrong_key, wrong_binding) in [(false, true), (true, false)] {
        let other_key = AuthorizationKey::new(Zeroizing::new([72; 32]));
        let foreign = seal(
            store.state().clone(),
            if wrong_key { &other_key } else { &key },
            if wrong_binding { &[24; 32] } else { &BINDING },
        )
        .unwrap();
        source.write(foreign.ciphertext().as_bytes());
        let foreign_file = file_identity(&source.path());
        assert_eq!(
            store
                .transfer_archive(&key, foreign.hash(), &source.path(), &destination.path())
                .err(),
            Some("authorization_state_integrity")
        );
        assert_eq!(file_identity(&source.path()), foreign_file);
        assert!(!destination.path().exists());
    }
    source.write(&saved.4);
    destination.write(b"different retained material");
    let different = file_identity(&destination.path());
    assert_eq!(
        store
            .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
            .err(),
        Some("authorization_archive_exists")
    );
    assert_eq!(fs::read(source.path()).unwrap(), saved.4);
    assert_eq!(file_identity(&destination.path()), different);
    fs::remove_file(destination.path()).unwrap();
    store
        .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
        .unwrap();
    let retained = file_identity(&destination.path());
    let mut changed = store.state().clone();
    changed.previous_hash = decode_hash(&store.expected_hash()).unwrap();
    changed.history.push(AuthorizationDecision::Locked);
    let third = seal(changed, &key, &BINDING).unwrap();
    source.write(third.ciphertext().as_bytes());
    let third_file = file_identity(&source.path());
    assert_eq!(
        store
            .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
            .err(),
        Some("authorization_state_mismatch")
    );
    assert_eq!(file_identity(&source.path()), third_file);
    assert_eq!(file_identity(&destination.path()), retained);
    fs::remove_file(source.path()).unwrap();
    destination.write(third.ciphertext().as_bytes());
    let third_destination = file_identity(&destination.path());
    assert_eq!(
        store
            .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
            .err(),
        Some("authorization_state_mismatch")
    );
    assert!(!source.path().exists());
    assert_eq!(file_identity(&destination.path()), third_destination);
    fs::remove_file(destination.path()).unwrap();
    assert_eq!(
        store
            .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
            .err(),
        Some("authorization_archive_unavailable")
    );
    assert!(!source.path().exists());
    assert!(!destination.path().exists());
    destination.write(&saved.4);
    let restored = file_identity(&destination.path());
    store
        .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
        .unwrap();
    assert_eq!(file_identity(&destination.path()), restored);
    assert_eq!(file_identity(&current.path()), before);
    store.verify_current(&key).unwrap();
    current.assert_only_target();
    destination.assert_only_target();
}

#[test]
fn archive_transfer_refuses_unsafe_locations_files_and_competing_owners_before_a_fresh_transfer() {
    let current = Directory::new();
    let source = Directory::new();
    let destination = Directory::new();
    let configuration = Directory::new();
    let checkpoint = Directory::new();
    let (key, _, mut store) = current.initialize();
    let archive = store.archive(&key, &source.path()).unwrap();
    let before = file_identity(&current.path());
    let original = file_identity(&source.path());
    for (selected_source, selected_destination) in [
        (current.path(), destination.path()),
        (source.path(), current.path()),
        (source.path(), source.0.join("another.enc")),
        (configuration.path(), destination.path()),
        (source.path(), checkpoint.path()),
        (
            source.path(),
            source
                .0
                .join("../")
                .join(source.0.file_name().unwrap())
                .join("another.enc"),
        ),
    ] {
        assert_eq!(
            validate_archive_transfer_location(
                &selected_source,
                &selected_destination,
                &current.path(),
                &configuration.path(),
                &checkpoint.path(),
            ),
            Err("authorization_archive_invalid_target")
        );
    }
    validate_archive_transfer_location(
        &source.path(),
        &destination.path(),
        &current.path(),
        &configuration.path(),
        &checkpoint.path(),
    )
    .unwrap();
    for path in [source.path(), destination.path()] {
        let owner = Target::open(&path, Role::AuthorizationArchive).unwrap();
        owner.lock().unwrap();
        assert_eq!(
            store
                .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
                .err(),
            Some("authorization_archive_busy")
        );
        assert_eq!(file_identity(&source.path()), original);
        assert!(!destination.path().exists());
        drop(owner);
    }
    fs::set_permissions(source.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        store
            .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
            .err(),
        Some("authorization_archive_permissions")
    );
    fs::set_permissions(source.path(), Permissions::from_mode(0o600)).unwrap();
    symlink(source.path(), destination.path()).unwrap();
    assert_eq!(
        store
            .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
            .err(),
        Some("authorization_archive_invalid_target")
    );
    fs::remove_file(destination.path()).unwrap();
    fs::hard_link(source.path(), destination.path()).unwrap();
    assert_eq!(
        store
            .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
            .err(),
        Some("authorization_archive_invalid_target")
    );
    fs::remove_file(destination.path()).unwrap();
    destination.write(&original.4);
    fs::set_permissions(destination.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        store
            .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
            .err(),
        Some("authorization_archive_permissions")
    );
    fs::set_permissions(destination.path(), Permissions::from_mode(0o600)).unwrap();
    let retained = file_identity(&destination.path());
    store
        .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
        .unwrap();
    assert!(!source.path().exists());
    assert_eq!(file_identity(&destination.path()), retained);
    assert_eq!(file_identity(&current.path()), before);
    store.verify_current(&key).unwrap();
    current.assert_only_target();
    destination.assert_only_target();
}

#[test]
fn verified_source_release_rejects_replaced_entries_and_nonarchive_owners_without_removing_their_files()
 {
    let source = Directory::new();
    let destination = Directory::new();
    let current = Directory::new();
    let (key, _, mut store) = current.initialize();
    let receipt = store.archive(&key, &source.path()).unwrap();
    let target = Target::open(&source.path(), Role::AuthorizationArchive).unwrap();
    target.lock().unwrap();
    let (file, ciphertext) = target.read().unwrap();
    fs::rename(source.path(), source.0.join("retained-source.enc")).unwrap();
    source.write(b"a replacement entry must not be unlinked");
    let third = file_identity(&source.path());
    assert_eq!(
        target.remove_verified(&file),
        Err("authorization_archive_invalid_target")
    );
    assert_eq!(file_identity(&source.path()), third);
    fs::remove_file(source.path()).unwrap();
    fs::rename(source.0.join("retained-source.enc"), source.path()).unwrap();
    for role in [
        Role::AuthorizationState,
        Role::Configuration,
        Role::Checkpoint,
    ] {
        let other = Target::open(&source.path(), role).unwrap();
        assert!(other.remove_verified(&file).is_err());
        assert_eq!(fs::read(source.path()).unwrap(), ciphertext.as_bytes());
    }
    fs::set_permissions(source.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        target.remove_verified(&file),
        Err("authorization_archive_permissions")
    );
    fs::set_permissions(source.path(), Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(source.path(), source.0.join("hardlink")).unwrap();
    assert_eq!(
        target.remove_verified(&file),
        Err("authorization_archive_invalid_target")
    );
    fs::remove_file(source.0.join("hardlink")).unwrap();
    assert_eq!(fs::read(source.path()).unwrap(), ciphertext.as_bytes());
    drop(file);
    drop(target);
    store
        .transfer_archive(&key, receipt.hash(), &source.path(), &destination.path())
        .unwrap();
    assert!(!source.path().exists());
    assert_eq!(fs::read(destination.path()).unwrap(), ciphertext.as_bytes());
    current.assert_only_target();
    destination.assert_only_target();
}

#[test]
fn changed_current_retires_transfer_owner_before_archive_changes_and_a_fresh_owner_recovers() {
    let current = Directory::new();
    let source = Directory::new();
    let destination = Directory::new();
    let (key, current_hash, mut store) = current.initialize();
    let archive = store.archive(&key, &source.path()).unwrap();
    let original = file_identity(&current.path());
    let saved = file_identity(&source.path());
    let mut corrupted = original.4.clone();
    corrupted[0] = if corrupted[0] == b'0' { b'1' } else { b'0' };
    current.write(&corrupted);
    let damaged = file_identity(&current.path());
    assert_eq!(
        store
            .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
            .err(),
        Some("authorization_state_mismatch")
    );
    assert_eq!(file_identity(&current.path()), damaged);
    assert_eq!(file_identity(&source.path()), saved);
    assert!(!destination.path().exists());
    current.write(&original.4);
    assert_eq!(
        store
            .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
            .err(),
        Some("authorization_state_retired")
    );
    drop(store);
    let mut fresh =
        AuthorizationStateStore::load(&current.path(), &current_hash, &key, &BINDING).unwrap();
    let restored = file_identity(&current.path());
    fresh
        .transfer_archive(&key, archive.hash(), &source.path(), &destination.path())
        .unwrap();
    assert_eq!(file_identity(&current.path()), restored);
    assert_eq!(fs::read(destination.path()).unwrap(), saved.4);
    assert!(!source.path().exists());
    assert!(fresh.state().locked());
    assert_eq!(fresh.state().revision(), 1);
    current.assert_only_target();
    destination.assert_only_target();
}
