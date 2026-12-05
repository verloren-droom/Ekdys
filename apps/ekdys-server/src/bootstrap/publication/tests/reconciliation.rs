use super::*;

#[test]
fn retained_expectations_observe_publication_and_equal_pins_without_altering_either_file() {
    let directory = Directory::new();
    let original_payload = payload();
    let (original, root, old_hash) = signed(&original_payload);
    directory.write(&original);
    let pending = directory.0.join(".ekdys-private-retained.pending");
    fs::write(&pending, b"synthetic unowned pending marker").unwrap();
    fs::set_permissions(&pending, Permissions::from_mode(0o600)).unwrap();
    let pending_before = snapshot(&pending);
    let previous = snapshot(&directory.path());
    let trust = BootstrapTrust::from_hex(&root, &old_hash).unwrap();
    directory.initialize(&trust);
    let mut restricted = original_payload;
    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let (candidate, _, new_hash) = signed(&restricted);
    let publication = CredentialPublication::new(&trust, &new_hash).unwrap();

    assert_eq!(
        publication.reconcile(&directory.path(), &directory.checkpoint()),
        Ok(CredentialMatch::Previous)
    );
    assert_eq!(snapshot(&directory.path()), previous);
    assert_eq!(snapshot(&pending), pending_before);
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &candidate),
        Ok(())
    );
    let proposed = snapshot(&directory.path());
    assert_ne!(proposed.1, previous.1);
    assert_eq!(
        publication.reconcile(&directory.path(), &directory.checkpoint()),
        Ok(CredentialMatch::Proposed)
    );
    let proposed_trust = trust.for_configuration(&new_hash).unwrap();
    let equal_expectations = CredentialPublication::new(&proposed_trust, &new_hash).unwrap();
    assert_eq!(
        equal_expectations.reconcile(&directory.path(), &directory.checkpoint()),
        Ok(CredentialMatch::Same)
    );
    assert_eq!(snapshot(&directory.path()), proposed);
    assert_eq!(snapshot(&pending), pending_before);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
    // Observation neither learns a new startup pin nor permits automatic retry.
    assert_eq!(
        BootstrapConfiguration::from_json(&candidate, &trust).err(),
        Some("bootstrap_configuration_mismatch")
    );
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &candidate),
        Err("credential_checkpoint_mismatch")
    );
    assert_eq!(snapshot(&directory.path()), proposed);
}

#[test]
fn invalid_material_unexpected_snapshot_and_busy_lock_preserve_evidence_then_recover() {
    let directory = Directory::new();
    let original_payload = payload();
    let (original, root, old_hash) = signed(&original_payload);
    directory.write(&original);
    let trust = BootstrapTrust::from_hex(&root, &old_hash).unwrap();
    directory.initialize(&trust);
    let mut restricted = original_payload.clone();
    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let (_, _, new_hash) = signed(&restricted);
    let publication = CredentialPublication::new(&trust, &new_hash).unwrap();
    assert_eq!(
        publication.reconcile(&directory.path(), &directory.checkpoint()),
        Ok(CredentialMatch::Previous)
    );
    let pending = directory.0.join(".ekdys-private-retained.pending");
    fs::write(&pending, b"synthetic unrelated publication").unwrap();
    fs::set_permissions(&pending, Permissions::from_mode(0o600)).unwrap();
    let pending_before = snapshot(&pending);
    let mut invalid_signature: serde_json::Value = serde_json::from_str(&original).unwrap();
    invalid_signature["signature"] = serde_json::json!("0".repeat(128));
    let mut unrelated = original_payload;
    unrelated["subjects"][1]["credentialHash"] = serde_json::Value::Null;
    let (unexpected, _, _) = signed(&unrelated);
    for (raw, error) in [
        ("{invalid".to_owned(), "invalid_bootstrap"),
        (
            invalid_signature.to_string(),
            "bootstrap_verification_failed",
        ),
        (unexpected, "bootstrap_configuration_mismatch"),
    ] {
        directory.write(&raw);
        let before = snapshot(&directory.path());
        assert_eq!(
            publication.reconcile(&directory.path(), &directory.checkpoint()),
            Err(error)
        );
        assert_eq!(snapshot(&directory.path()), before);
        assert_eq!(snapshot(&pending), pending_before);
        assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
    }
    directory.write(&original);
    let restored = snapshot(&directory.path());
    let owner = open_directory(&directory.0, Role::Configuration).unwrap();
    owner.try_lock().unwrap();
    assert_eq!(
        publication.reconcile(&directory.path(), &directory.checkpoint()),
        Err("credential_publication_busy")
    );
    assert_eq!(snapshot(&directory.path()), restored);
    assert_eq!(snapshot(&pending), pending_before);
    drop(owner);
    assert_eq!(
        publication.reconcile(&directory.path(), &directory.checkpoint()),
        Ok(CredentialMatch::Previous)
    );
    assert_eq!(snapshot(&directory.path()), restored);
    assert_eq!(snapshot(&pending), pending_before);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
}
