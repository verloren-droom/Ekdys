use super::*;

pub(super) fn reconcile(
    fixture: &StartupDirectory,
    path: &Path,
    old_hash: &str,
    new_hash: &str,
    stdout: OutputMode,
) -> (Output, bool) {
    let checkpoint_before = file_state(&fixture.checkpoint_path());
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--reconcile-credentials")
        .arg(path)
        .arg(fixture.checkpoint_path())
        .arg(fixture.trusted_key())
        .arg(old_hash)
        .arg(new_hash)
        .env("EKDYS_SERVER_PORT", "invalid-port")
        .stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, stdout, OutputMode::Capture).unwrap();
    // Keep the writer open until the child has exited. Reconciliation must not
    // depend on stdin EOF, normal startup configuration, or worker execution.
    let input = owner.take_stdin().unwrap();
    let result = owner.finish(Duration::from_secs(5));
    drop(input);
    let result = result.expect("reconciliation output and direct child cleanup");
    assert!(!fixture.0.join("worker-started").try_exists().unwrap());
    assert_eq!(file_state(&fixture.checkpoint_path()), checkpoint_before);
    result
}

#[test]
fn reconciliation_observes_old_and_same_without_publishing_or_cleaning_pending_files() {
    let fixture = StartupDirectory::new();
    let path = fixture.0.join("credentials.json");
    let original_payload = bootstrap_payload();
    let original = sign_policy(&fixture, &original_payload);
    fixture.write("credentials.json", &original.envelope, 0o600);
    let mut restricted: serde_json::Value = serde_json::from_str(&original_payload).unwrap();
    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let candidate = sign_policy(&fixture, &restricted.to_string());
    fixture.write(
        ".unowned-publication.pending",
        b"synthetic pending evidence",
        0o600,
    );
    let pending = fixture.0.join(".unowned-publication.pending");
    let before = file_state(&path);
    let pending_before = file_state(&pending);
    let entries_before = directory_entries(&fixture.0);

    let directory_lock = fs::File::open(&fixture.0).unwrap();
    directory_lock.try_lock().unwrap();
    let busy = reconcile(
        &fixture,
        &path,
        &original.hash,
        &candidate.hash,
        OutputMode::Capture,
    );
    assert_publication(&busy, 1, b"", b"credential_publication_busy\n");
    assert_eq!(file_state(&path), before);
    assert_eq!(file_state(&pending), pending_before);
    drop(directory_lock);

    let old = reconcile(
        &fixture,
        &path,
        &original.hash,
        &candidate.hash,
        OutputMode::Capture,
    );
    assert_publication(
        &old,
        0,
        format!("configuration_reconciled old {}\n", original.hash).as_bytes(),
        b"",
    );
    let same = reconcile(
        &fixture,
        &path,
        &original.hash,
        &original.hash,
        OutputMode::Capture,
    );
    assert_publication(
        &same,
        0,
        format!("configuration_reconciled same {}\n", original.hash).as_bytes(),
        b"",
    );
    let lost_response = reconcile(
        &fixture,
        &path,
        &original.hash,
        &candidate.hash,
        OutputMode::Disconnected,
    );
    assert_publication(
        &lost_response,
        1,
        b"",
        b"credential_reconciliation_unknown\n",
    );
    assert_eq!(file_state(&path), before);
    assert_eq!(file_state(&pending), pending_before);
    assert_eq!(directory_entries(&fixture.0), entries_before);
    check_current(&fixture, &original.hash, b"");
    check_current(
        &fixture,
        &candidate.hash,
        b"credential_checkpoint_mismatch\n",
    );
}

#[test]
fn reconciliation_rejects_untrusted_or_unsafe_snapshots_then_recovers_without_installing() {
    let fixture = StartupDirectory::new();
    let path = fixture.0.join("credentials.json");
    let original_payload = bootstrap_payload();
    let original = sign_policy(&fixture, &original_payload);
    fixture.write("credentials.json", &original.envelope, 0o600);
    let wrong_old = "1".repeat(64);
    let wrong_new = "2".repeat(64);
    let before = file_state(&path);
    let mismatch = reconcile(&fixture, &path, &wrong_old, &wrong_new, OutputMode::Capture);
    assert_publication(&mismatch, 1, b"", b"credential_checkpoint_mismatch\n");
    assert_eq!(file_state(&path), before);

    let mut damaged: serde_json::Value = serde_json::from_slice(&original.envelope).unwrap();
    let signature = damaged["signature"].as_str().unwrap();
    let first = if signature.starts_with('0') { "1" } else { "0" };
    damaged["signature"] = format!("{first}{}", &signature[1..]).into();
    fixture.write("credentials.json", damaged.to_string().as_bytes(), 0o600);
    let damaged_before = file_state(&path);
    let invalid_signature = reconcile(
        &fixture,
        &path,
        &original.hash,
        &wrong_new,
        OutputMode::Capture,
    );
    assert_publication(
        &invalid_signature,
        1,
        b"",
        b"bootstrap_verification_failed\n",
    );
    assert_eq!(file_state(&path), damaged_before);

    // An independently authenticated digest does not make an invalid schema
    // acceptable. This fixture is signed outside the strict production signer.
    let mut invalid: serde_json::Value = serde_json::from_str(&original_payload).unwrap();
    invalid["subjects"][0]
        .as_object_mut()
        .unwrap()
        .remove("credentialHash");
    let invalid_payload = invalid.to_string();
    let invalid_hash = configuration_hash(&invalid_payload);
    let (invalid_envelope, root) = signed_configuration(&invalid_payload);
    assert_eq!(root, fixture.trusted_key());
    fixture.write("credentials.json", invalid_envelope.as_bytes(), 0o600);
    fixture.write_checkpoint(&invalid_hash);
    let invalid_before = file_state(&path);
    let invalid_schema = reconcile(
        &fixture,
        &path,
        &wrong_old,
        &invalid_hash,
        OutputMode::Capture,
    );
    assert_publication(&invalid_schema, 1, b"", b"invalid_credentials\n");
    assert_eq!(file_state(&path), invalid_before);

    // Repair is an explicit fixture-owner action; the reconciler itself never
    // overwrites a bad snapshot or changes a target's permissions.
    fixture.write("credentials.json", &original.envelope, 0o644);
    fixture.write_checkpoint(&original.hash);
    let non_private = file_state(&path);
    let unsafe_mode = reconcile(
        &fixture,
        &path,
        &original.hash,
        &wrong_new,
        OutputMode::Capture,
    );
    assert_publication(
        &unsafe_mode,
        1,
        b"",
        b"credential_publication_invalid_target\n",
    );
    assert_eq!(file_state(&path), non_private);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let restored = file_state(&path);
    let saved = fixture.0.join("credentials.saved");
    fs::rename(&path, &saved).unwrap();
    symlink(&saved, &path).unwrap();
    let unsafe_link = reconcile(
        &fixture,
        &path,
        &original.hash,
        &wrong_new,
        OutputMode::Capture,
    );
    assert_publication(
        &unsafe_link,
        1,
        b"",
        b"credential_publication_invalid_target\n",
    );
    assert!(
        fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(file_state(&saved), restored);
    fs::remove_file(&path).unwrap();
    fs::rename(&saved, &path).unwrap();

    let recovered = reconcile(
        &fixture,
        &path,
        &original.hash,
        &wrong_new,
        OutputMode::Capture,
    );
    assert_publication(
        &recovered,
        0,
        format!("configuration_reconciled old {}\n", original.hash).as_bytes(),
        b"",
    );
    assert_eq!(file_state(&path), restored);
    check_current(&fixture, &original.hash, b"");
}
