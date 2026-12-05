use super::*;

fn write_checkpoint(directory: &Directory, raw: &[u8]) {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(directory.checkpoint())
        .unwrap();
    file.write_all(raw).unwrap();
    file.set_permissions(Permissions::from_mode(0o600)).unwrap();
}

// These are explicit private constructions of valid intermediate disk states.
// They do not simulate SIGKILL, synchronization failure or power loss.
fn stage_checkpoint(directory: &Directory, state: Checkpoint) {
    let configuration = directory.path();
    let checkpoint = directory.checkpoint();
    let files = LockedFiles::open(&configuration, &checkpoint).unwrap();
    files.checkpoint.replace(&state.bytes()).unwrap();
}

#[test]
fn pending_old_refuses_loading_and_replay_then_explicit_recovery_advances_both_files() {
    let directory = Directory::new();
    let original_payload = payload();
    let (original, root, old_hash) = signed(&original_payload);
    let trust = BootstrapTrust::from_hex(&root, &old_hash).unwrap();
    directory.write(&original);
    directory.initialize(&trust);
    let mut restricted = original_payload;
    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let (candidate, _, new_hash) = signed(&restricted);
    let proposed = trust.for_configuration(&new_hash).unwrap();
    let publication = CredentialPublication::new(&trust, &new_hash).unwrap();
    assert!(load_configuration(&directory.path(), &directory.checkpoint(), &trust).is_ok());
    let original_before = snapshot(&directory.path());
    let ready_before = snapshot(&directory.checkpoint());
    assert_eq!(
        publication.recover(&directory.path(), &directory.checkpoint(), &candidate),
        Err("credential_checkpoint_mismatch")
    );
    assert_eq!(snapshot(&directory.path()), original_before);
    assert_eq!(snapshot(&directory.checkpoint()), ready_before);

    stage_checkpoint(&directory, Checkpoint::pending(&trust, &proposed));
    let pending_before = snapshot(&directory.checkpoint());
    for expectation in [&trust, &proposed] {
        assert_eq!(
            load_configuration(&directory.path(), &directory.checkpoint(), expectation).err(),
            Some("credential_checkpoint_pending")
        );
    }
    assert_eq!(
        publication.reconcile(&directory.path(), &directory.checkpoint()),
        Err("credential_checkpoint_pending")
    );
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &candidate),
        Err("credential_checkpoint_pending")
    );
    let mut invalid: serde_json::Value = serde_json::from_str(&candidate).unwrap();
    invalid["signature"] = serde_json::json!("0".repeat(128));
    assert_eq!(
        publication.recover(
            &directory.path(),
            &directory.checkpoint(),
            &invalid.to_string()
        ),
        Err("bootstrap_verification_failed")
    );
    assert_eq!(snapshot(&directory.path()), original_before);
    assert_eq!(snapshot(&directory.checkpoint()), pending_before);
    assert_eq!(
        initialize_checkpoint(&directory.path(), &directory.checkpoint(), &trust),
        Err("credential_checkpoint_exists")
    );
    assert_eq!(snapshot(&directory.checkpoint()), pending_before);
    assert_eq!(
        publication.recover(&directory.path(), &directory.checkpoint(), &candidate),
        Ok(())
    );
    let installed = snapshot(&directory.path());
    assert_eq!(installed.0, candidate.as_bytes());
    assert_ne!(installed.1, original_before.1);
    assert_eq!(
        load_configuration(&directory.path(), &directory.checkpoint(), &trust).err(),
        Some("credential_checkpoint_mismatch")
    );
    let loaded = load_configuration(&directory.path(), &directory.checkpoint(), &proposed).unwrap();
    assert_eq!(
        loaded.into_parts().0.subject_ids(),
        ["subject:alice", "subject:bob"]
    );
    assert_eq!(
        publication.reconcile(&directory.path(), &directory.checkpoint()),
        Ok(CredentialMatch::Proposed)
    );
    assert_eq!(snapshot(&directory.path()), installed);
    directory.assert_only_target();
}

#[test]
fn pending_new_and_lost_ready_response_recover_without_reinstalling_policy_or_equal_pins() {
    let directory = Directory::new();
    let original_payload = payload();
    let (original, root, old_hash) = signed(&original_payload);
    let trust = BootstrapTrust::from_hex(&root, &old_hash).unwrap();
    directory.write(&original);
    directory.initialize(&trust);
    let mut restricted = original_payload;
    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let (candidate, _, new_hash) = signed(&restricted);
    let proposed = trust.for_configuration(&new_hash).unwrap();
    let publication = CredentialPublication::new(&trust, &new_hash).unwrap();
    let retained = directory.1.join(".ekdys-private-unowned.pending");
    fs::write(&retained, b"synthetic unrelated checkpoint material").unwrap();
    fs::set_permissions(&retained, Permissions::from_mode(0o600)).unwrap();
    let retained_before = snapshot(&retained);
    stage_checkpoint(&directory, Checkpoint::pending(&trust, &proposed));
    {
        let path = directory.path();
        let checkpoint = directory.checkpoint();
        let files = LockedFiles::open(&path, &checkpoint).unwrap();
        files.configuration.replace(candidate.as_bytes()).unwrap();
    }
    let installed = snapshot(&directory.path());
    let pending = snapshot(&directory.checkpoint());
    assert_eq!(
        load_configuration(&directory.path(), &directory.checkpoint(), &proposed).err(),
        Some("credential_checkpoint_pending")
    );
    assert_eq!(
        publication.recover(
            &directory.path(),
            &directory.checkpoint(),
            "invalid mandatory candidate"
        ),
        Err("invalid_bootstrap")
    );
    assert_eq!(snapshot(&directory.path()), installed);
    assert_eq!(snapshot(&directory.checkpoint()), pending);
    assert_eq!(
        publication.recover(&directory.path(), &directory.checkpoint(), &candidate),
        Ok(())
    );
    let ready = snapshot(&directory.checkpoint());
    assert_ne!(ready.1, pending.1);
    assert_eq!(snapshot(&directory.path()), installed);
    assert_eq!(
        publication.recover(&directory.path(), &directory.checkpoint(), &candidate),
        Ok(())
    );
    assert_eq!(snapshot(&directory.path()), installed);
    assert_eq!(snapshot(&directory.checkpoint()), ready);
    let equal = CredentialPublication::new(&proposed, &new_hash).unwrap();
    assert_eq!(
        equal.recover(&directory.path(), &directory.checkpoint(), &candidate),
        Ok(())
    );
    assert_eq!(snapshot(&directory.checkpoint()), ready);
    stage_checkpoint(&directory, Checkpoint::pending(&proposed, &proposed));
    assert_eq!(
        equal.recover(&directory.path(), &directory.checkpoint(), &candidate),
        Ok(())
    );
    assert_eq!(snapshot(&directory.path()), installed);
    assert_eq!(
        equal.reconcile(&directory.path(), &directory.checkpoint()),
        Ok(CredentialMatch::Same)
    );
    assert_eq!(snapshot(&retained), retained_before);
    assert_eq!(fs::read_dir(&directory.1).unwrap().count(), 2);
}

#[test]
fn checkpoint_schema_root_and_reserved_hash_errors_preserve_both_files_until_repaired() {
    let directory = Directory::new();
    let original_payload = payload();
    let (original, root, old_hash) = signed(&original_payload);
    let trust = BootstrapTrust::from_hex(&root, &old_hash).unwrap();
    directory.write(&original);
    assert_eq!(
        load_configuration(&directory.path(), &directory.checkpoint(), &trust).err(),
        Some("credential_checkpoint_unavailable")
    );
    directory.initialize(&trust);
    let original_before = snapshot(&directory.path());
    let ready = Checkpoint::ready(&trust).bytes();
    let publication = CredentialPublication::new(&trust, &old_hash).unwrap();
    for raw in [
        format!(r#"{{"phase":"ready","root":"{root}","hash":"{old_hash}","extra":0}}"#),
        format!(r#"{{"phase":"ready","root":"{root}","hash":"{old_hash}","hash":"{old_hash}"}}"#),
        format!(r#"{{"phase":"ready","root":"{root}"}}"#),
        format!(
            r#"{{"phase":"ready","root":"{}","hash":"{old_hash}"}}"#,
            root.to_uppercase()
        ),
        format!(r#"{{"phase":"pending","root":"{root}","oldHash":"{old_hash}"}}"#),
        " ".repeat(crate::private_file::MAX_CHECKPOINT_BYTES + 1),
    ] {
        write_checkpoint(&directory, raw.as_bytes());
        let checkpoint_before = snapshot(&directory.checkpoint());
        assert_eq!(
            load_configuration(&directory.path(), &directory.checkpoint(), &trust).err(),
            Some("invalid_credential_checkpoint")
        );
        assert_eq!(
            publication.recover(&directory.path(), &directory.checkpoint(), &original),
            Err("invalid_credential_checkpoint")
        );
        assert_eq!(snapshot(&directory.path()), original_before);
        assert_eq!(snapshot(&directory.checkpoint()), checkpoint_before);
    }
    let wrong_root = BootstrapTrust::from_hex(&"3".repeat(64), &old_hash).unwrap();
    let wrong_hash = trust.for_configuration(&"4".repeat(64)).unwrap();
    for invalid in [
        Checkpoint::ready(&wrong_root),
        Checkpoint::ready(&wrong_hash),
        Checkpoint::pending(&wrong_root, &trust),
        Checkpoint::pending(&trust, &wrong_hash),
    ] {
        let pending = matches!(invalid, Checkpoint::Pending { .. });
        write_checkpoint(&directory, &invalid.bytes());
        let before = snapshot(&directory.checkpoint());
        assert_eq!(
            load_configuration(&directory.path(), &directory.checkpoint(), &trust).err(),
            Some(if pending {
                "credential_checkpoint_pending"
            } else {
                "credential_checkpoint_mismatch"
            })
        );
        assert_eq!(
            publication.recover(&directory.path(), &directory.checkpoint(), &original),
            Err("credential_checkpoint_mismatch")
        );
        assert_eq!(snapshot(&directory.path()), original_before);
        assert_eq!(snapshot(&directory.checkpoint()), before);
    }
    write_checkpoint(&directory, &ready);
    let ready_before = snapshot(&directory.checkpoint());
    assert_eq!(
        initialize_checkpoint(&directory.path(), &directory.checkpoint(), &trust),
        Err("credential_checkpoint_exists")
    );
    assert!(load_configuration(&directory.path(), &directory.checkpoint(), &trust).is_ok());
    assert_eq!(snapshot(&directory.path()), original_before);
    assert_eq!(snapshot(&directory.checkpoint()), ready_before);
}

#[test]
fn independent_private_directories_and_each_lock_are_required_before_normal_loading_recovers() {
    let directory = Directory::new();
    let (original, root, hash) = signed(&payload());
    let trust = BootstrapTrust::from_hex(&root, &hash).unwrap();
    directory.write(&original);
    let colocated = directory.0.join("checkpoint.json");
    assert_eq!(
        initialize_checkpoint(&directory.path(), &colocated, &trust),
        Err("credential_checkpoint_invalid_target")
    );
    assert!(!colocated.exists());
    directory.initialize(&trust);
    let original_before = snapshot(&directory.path());
    let checkpoint_before = snapshot(&directory.checkpoint());
    for (path, role) in [
        (&directory.1, Role::Checkpoint),
        (&directory.0, Role::Configuration),
    ] {
        let owner = open_directory(path, role).unwrap();
        owner.try_lock().unwrap();
        assert_eq!(
            load_configuration(&directory.path(), &directory.checkpoint(), &trust).err(),
            Some("credential_publication_busy")
        );
        assert_eq!(snapshot(&directory.path()), original_before);
        assert_eq!(snapshot(&directory.checkpoint()), checkpoint_before);
        drop(owner);
        assert!(load_configuration(&directory.path(), &directory.checkpoint(), &trust).is_ok());
    }
    fs::set_permissions(directory.checkpoint(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        load_configuration(&directory.path(), &directory.checkpoint(), &trust).err(),
        Some("credential_checkpoint_invalid_target")
    );
    fs::set_permissions(directory.checkpoint(), Permissions::from_mode(0o600)).unwrap();
    let alias = directory.1.join("linked-checkpoint");
    fs::hard_link(directory.checkpoint(), &alias).unwrap();
    assert_eq!(
        load_configuration(&directory.path(), &directory.checkpoint(), &trust).err(),
        Some("credential_checkpoint_invalid_target")
    );
    fs::remove_file(&alias).unwrap();
    fs::rename(directory.checkpoint(), &alias).unwrap();
    symlink(&alias, directory.checkpoint()).unwrap();
    assert_eq!(
        load_configuration(&directory.path(), &directory.checkpoint(), &trust).err(),
        Some("credential_checkpoint_invalid_target")
    );
    fs::remove_file(directory.checkpoint()).unwrap();
    fs::rename(&alias, directory.checkpoint()).unwrap();
    assert!(load_configuration(&directory.path(), &directory.checkpoint(), &trust).is_ok());
    assert_eq!(snapshot(&directory.path()), original_before);
    assert_eq!(snapshot(&directory.checkpoint()), checkpoint_before);
}
