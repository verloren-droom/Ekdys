use super::*;

fn command(
    fixture: &StartupDirectory,
    mode: &str,
    checkpoint: &Path,
    old_hash: &str,
    candidate: Option<&Policy>,
    stdout: OutputMode,
) -> (Output, bool) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg(mode)
        .arg(fixture.0.join("credentials.json"))
        .arg(checkpoint)
        .arg(fixture.trusted_key())
        .arg(old_hash)
        .env("EKDYS_SERVER_PORT", "invalid-port")
        .stdin(Stdio::piped());
    if let Some(candidate) = candidate {
        command.arg(&candidate.hash);
    }
    let mut owner = ChildOwner::spawn(command, stdout, OutputMode::Capture).unwrap();
    let mut input = owner.take_stdin().unwrap();
    let written = candidate.map(|candidate| input.write_all(&candidate.envelope));
    let live_input = if candidate.is_some() {
        drop(input);
        None
    } else {
        // Initialization has no stdin protocol. It must complete while a
        // writer remains open and the normal service port is invalid.
        Some(input)
    };
    let completed = owner.finish(Duration::from_secs(5));
    drop(live_input);
    let result = completed.expect("checkpoint command output and direct child cleanup");
    if let Some(Err(error)) = written {
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
    assert!(!fixture.0.join("worker-started").try_exists().unwrap());
    result
}

fn pending(fixture: &StartupDirectory, old_hash: &str, new_hash: &str) {
    // Explicit crash-state fixture, not evidence of a real kill or power loss.
    fixture.write(
        "checkpoint/current.json",
        serde_json::json!({
            "phase":"pending", "root":fixture.trusted_key(),
            "oldHash":old_hash, "newHash":new_hash,
        })
        .to_string()
        .as_bytes(),
        0o600,
    );
}

fn ready(fixture: &StartupDirectory, hash: &str) {
    let checkpoint: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.checkpoint_path()).unwrap()).unwrap();
    assert_eq!(
        checkpoint,
        serde_json::json!({"phase":"ready", "root":fixture.trusted_key(), "hash":hash}),
    );
}

fn startup_refused(fixture: &StartupDirectory, hash: &str, error: &[u8]) {
    fixture.reset_worker_markers();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--serve")
        .arg(fixture.0.join("certificate.pem"))
        .arg(fixture.0.join("private-key.pem"))
        .arg(fixture.0.join("credentials.json"))
        .arg(fixture.checkpoint_path())
        .arg(fixture.trusted_key())
        .arg(hash)
        .arg(fixture.0.join("worker"))
        .arg(fixture.0.join("application"))
        .arg(fixture.0.join("extension"))
        .env_remove("EKDYS_SERVER_PORT")
        .stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let input = owner.take_stdin().unwrap();
    let result = owner.finish(Duration::from_secs(5));
    drop(input);
    assert_publication(&result.unwrap(), 1, b"", error);
    assert!(!fixture.0.join("worker-started").try_exists().unwrap());
}

fn assert_authenticated_worker(startup: &(Output, bool)) {
    assert_eq!(startup.0.status.code(), Some(1));
    assert_eq!(startup.0.stderr, b"worker_exited\n");
    assert!(startup.1);
    let output = std::str::from_utf8(&startup.0.stdout).unwrap();
    assert!(output.starts_with("control_challenge "));
    assert_eq!(
        output
            .lines()
            .filter(|line| *line == "control_authenticated")
            .count(),
        1
    );
    assert_eq!(
        output
            .lines()
            .filter(|line| line.starts_with("consent "))
            .count(),
        4
    );
    assert!(!output.contains("ready localhost:"));
}

#[test]
fn checkpoint_initialization_is_explicit_separate_and_exclusive_then_normal_startup_authenticates()
{
    let fixture = StartupDirectory::new();
    let path = fixture.0.join("credentials.json");
    let checkpoint = fixture.checkpoint_path();
    let before = file_state(&path);
    fs::remove_file(&checkpoint).unwrap();
    check_current(
        &fixture,
        fixture.configuration_hash(),
        b"credential_checkpoint_unavailable\n",
    );
    startup_refused(
        &fixture,
        fixture.configuration_hash(),
        b"credential_checkpoint_unavailable\n",
    );
    assert!(!checkpoint.exists());

    let wrong_hash = "1".repeat(64);
    let invalid = command(
        &fixture,
        "--initialize-credentials",
        &checkpoint,
        &wrong_hash,
        None,
        OutputMode::Capture,
    );
    assert_publication(&invalid, 1, b"", b"bootstrap_configuration_mismatch\n");
    assert!(!checkpoint.exists());
    assert_eq!(file_state(&path), before);
    let same_directory = fixture.0.join("checkpoint.json");
    let unsafe_target = command(
        &fixture,
        "--initialize-credentials",
        &same_directory,
        fixture.configuration_hash(),
        None,
        OutputMode::Capture,
    );
    assert_publication(
        &unsafe_target,
        1,
        b"",
        b"credential_checkpoint_invalid_target\n",
    );
    assert!(!same_directory.exists());

    let checkpoint_lock = fs::File::open(checkpoint.parent().unwrap()).unwrap();
    checkpoint_lock.try_lock().unwrap();
    let busy = command(
        &fixture,
        "--initialize-credentials",
        &checkpoint,
        fixture.configuration_hash(),
        None,
        OutputMode::Capture,
    );
    assert_publication(&busy, 1, b"", b"credential_publication_busy\n");
    assert!(!checkpoint.exists());
    drop(checkpoint_lock);
    let initialized = command(
        &fixture,
        "--initialize-credentials",
        &checkpoint,
        fixture.configuration_hash(),
        None,
        OutputMode::Capture,
    );
    assert_publication(
        &initialized,
        0,
        format!(
            "configuration_initialized {}\n",
            fixture.configuration_hash()
        )
        .as_bytes(),
        b"",
    );
    ready(&fixture, fixture.configuration_hash());
    let checkpoint_before = file_state(&checkpoint);
    let repeated = command(
        &fixture,
        "--initialize-credentials",
        &checkpoint,
        fixture.configuration_hash(),
        None,
        OutputMode::Capture,
    );
    assert_publication(&repeated, 1, b"", b"credential_checkpoint_exists\n");
    assert_eq!(file_state(&checkpoint), checkpoint_before);
    assert_eq!(file_state(&path), before);
    check_current(&fixture, fixture.configuration_hash(), b"");
    assert_authenticated_worker(&fixture.run(None));
}

#[test]
fn pending_checkpoint_blocks_every_read_until_verified_forward_recovery_and_lost_reply_confirmation()
 {
    let mut fixture = StartupDirectory::new();
    let path = fixture.0.join("credentials.json");
    let checkpoint = fixture.checkpoint_path();
    let original_payload = bootstrap_payload();
    let original = sign_policy(&fixture, &original_payload);
    let mut policy: serde_json::Value = serde_json::from_str(&original_payload).unwrap();
    policy["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let restricted = sign_policy(&fixture, &policy.to_string());
    policy["subjects"][1]["credentialHash"] = serde_json::Value::Null;
    let revoked = sign_policy(&fixture, &policy.to_string());
    fixture.write("credentials.json", &original.envelope, 0o600);
    fixture.write(
        ".unowned-publication.pending",
        b"synthetic pending evidence",
        0o600,
    );
    let orphan = fixture.0.join(".unowned-publication.pending");
    let orphan_before = file_state(&orphan);
    let ready_config = file_state(&path);
    let ready_checkpoint = file_state(&checkpoint);
    // Recovery cannot be used to start a fresh publication from ready old.
    let premature = command(
        &fixture,
        "--recover-credentials",
        &checkpoint,
        &original.hash,
        Some(&restricted),
        OutputMode::Capture,
    );
    assert_publication(&premature, 1, b"", b"credential_checkpoint_mismatch\n");
    assert_eq!(file_state(&path), ready_config);
    assert_eq!(file_state(&checkpoint), ready_checkpoint);
    pending(&fixture, &original.hash, &restricted.hash);
    let config_before = file_state(&path);
    let checkpoint_before = file_state(&checkpoint);
    for hash in [&original.hash, &restricted.hash] {
        check_current(&fixture, hash, b"credential_checkpoint_pending\n");
        startup_refused(&fixture, hash, b"credential_checkpoint_pending\n");
    }
    let observed = reconciliation::reconcile(
        &fixture,
        &path,
        &original.hash,
        &restricted.hash,
        OutputMode::Capture,
    );
    assert_publication(&observed, 1, b"", b"credential_checkpoint_pending\n");
    let wrong_pins = command(
        &fixture,
        "--recover-credentials",
        &checkpoint,
        &original.hash,
        Some(&revoked),
        OutputMode::Capture,
    );
    assert_publication(&wrong_pins, 1, b"", b"credential_checkpoint_mismatch\n");
    let mut damaged: serde_json::Value = serde_json::from_slice(&restricted.envelope).unwrap();
    let signature = damaged["signature"].as_str().unwrap();
    let first = if signature.starts_with('0') { "1" } else { "0" };
    damaged["signature"] = format!("{first}{}", &signature[1..]).into();
    let invalid = Policy {
        hash: restricted.hash.clone(),
        envelope: damaged.to_string().into_bytes(),
    };
    let rejected = command(
        &fixture,
        "--recover-credentials",
        &checkpoint,
        &original.hash,
        Some(&invalid),
        OutputMode::Capture,
    );
    assert_publication(&rejected, 1, b"", b"bootstrap_verification_failed\n");
    assert_eq!(file_state(&path), config_before);
    assert_eq!(file_state(&checkpoint), checkpoint_before);
    let recovered = command(
        &fixture,
        "--recover-credentials",
        &checkpoint,
        &original.hash,
        Some(&restricted),
        OutputMode::Capture,
    );
    assert_publication(
        &recovered,
        0,
        format!("configuration_recovered {}\n", restricted.hash).as_bytes(),
        b"",
    );
    assert_eq!(fs::read(&path).unwrap(), restricted.envelope);
    ready(&fixture, &restricted.hash);
    check_current(
        &fixture,
        &original.hash,
        b"credential_checkpoint_mismatch\n",
    );
    check_current(&fixture, &restricted.hash, b"");
    fixture.2 = restricted.hash.clone();
    assert_authenticated_worker(&fixture.run(None));
    fixture.reset_worker_markers();

    // This second explicit crash-state fixture represents the new snapshot
    // already installed while its independent authority remains pending.
    pending(&fixture, &restricted.hash, &revoked.hash);
    fixture.write("credentials.json", &revoked.envelope, 0o600);
    let installed = file_state(&path);
    check_current(&fixture, &revoked.hash, b"credential_checkpoint_pending\n");
    startup_refused(&fixture, &revoked.hash, b"credential_checkpoint_pending\n");
    let observed = reconciliation::reconcile(
        &fixture,
        &path,
        &restricted.hash,
        &revoked.hash,
        OutputMode::Capture,
    );
    assert_publication(&observed, 1, b"", b"credential_checkpoint_pending\n");
    let lost_reply = command(
        &fixture,
        "--recover-credentials",
        &checkpoint,
        &restricted.hash,
        Some(&revoked),
        OutputMode::Disconnected,
    );
    assert_publication(&lost_reply, 1, b"", b"credential_publication_unknown\n");
    ready(&fixture, &revoked.hash);
    assert_eq!(file_state(&path), installed);
    let checkpoint_ready = file_state(&checkpoint);
    let confirmed = command(
        &fixture,
        "--recover-credentials",
        &checkpoint,
        &restricted.hash,
        Some(&revoked),
        OutputMode::Capture,
    );
    assert_publication(
        &confirmed,
        0,
        format!("configuration_recovered {}\n", revoked.hash).as_bytes(),
        b"",
    );
    assert_eq!(file_state(&path), installed);
    assert_eq!(file_state(&checkpoint), checkpoint_ready);
    check_current(
        &fixture,
        &restricted.hash,
        b"credential_checkpoint_mismatch\n",
    );
    check_current(&fixture, &revoked.hash, b"");
    fixture.2 = revoked.hash.clone();
    assert_authenticated_worker(&fixture.run(None));
    fixture.reset_worker_markers();
    pending(&fixture, &revoked.hash, &revoked.hash);
    let same = command(
        &fixture,
        "--recover-credentials",
        &checkpoint,
        &revoked.hash,
        Some(&revoked),
        OutputMode::Capture,
    );
    assert_publication(
        &same,
        0,
        format!("configuration_recovered {}\n", revoked.hash).as_bytes(),
        b"",
    );
    ready(&fixture, &revoked.hash);
    assert_eq!(file_state(&path), installed);
    assert_eq!(file_state(&orphan), orphan_before);
}
