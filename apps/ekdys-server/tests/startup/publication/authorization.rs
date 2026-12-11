use super::*;

fn manage_disabled_deployment(fixture: &StartupDirectory) -> (Output, bool) {
    fixture.reset_worker_markers();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--serve")
        .arg(fixture.0.join("certificate.pem"))
        .arg(fixture.0.join("private-key.pem"))
        .arg(fixture.0.join("credentials.json"))
        .arg(fixture.checkpoint_path())
        .arg(fixture.trusted_key())
        .arg(fixture.configuration_hash())
        .arg(fixture.0.join("worker"))
        .arg(fixture.0.join("application"))
        .arg(fixture.0.join("extension"))
        .env("EKDYS_SERVER_PORT", "0")
        .stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let mut input = owner.take_stdin().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    authenticate_fixture(fixture, &mut owner, &mut input, deadline).unwrap();
    // No startup capability is permitted, so no startup yes is sent. A later
    // explicit fresh approval still cannot override the signed policy ceiling.
    input
        .write_all(b"status\napprove app\nyes\nstart app\nstatus\nquit\n")
        .unwrap();
    drop(input);
    let (output, timed_out) = owner.finish_at(deadline).unwrap();
    assert!(
        !timed_out,
        "policy management exceeded original startup budget"
    );
    let worker_started = fixture.0.join("worker-started").try_exists().unwrap();
    (output, worker_started)
}

#[test]
fn signed_capability_revocation_publishes_then_survives_fresh_authenticated_management_starts() {
    let mut fixture = StartupDirectory::new();
    let original_payload = bootstrap_payload();
    let original = sign_policy(&fixture, &original_payload);
    let initial = fixture.run(None);
    assert_eq!(initial.0.status.code(), Some(1));
    assert_eq!(initial.0.stderr, b"worker_exited\n");
    assert!(initial.1);
    assert_eq!(
        startup_messages(&initial.0.stdout)
            .iter()
            .filter(|line| line.starts_with("consent "))
            .count(),
        4
    );
    fixture.reset_worker_markers();

    let mut policy: serde_json::Value = serde_json::from_str(&original_payload).unwrap();
    for package in policy["authorization"].as_array_mut().unwrap() {
        package["capabilities"] = serde_json::json!([]);
    }
    let revoked = sign_policy(&fixture, &policy.to_string());
    let path = fixture.0.join("credentials.json");
    let checkpoint = fixture.checkpoint_path();
    fixture.write(
        ".unowned-authorization.pending",
        b"unrelated synthetic owner",
        0o600,
    );
    let orphan = fixture.0.join(".unowned-authorization.pending");
    let orphan_before = file_state(&orphan);
    let published = publish(
        &fixture,
        &path,
        &original.hash,
        &revoked,
        OutputMode::Capture,
        true,
    );
    assert_publication(
        &published,
        0,
        format!("configuration_published {}\n", revoked.hash).as_bytes(),
        b"",
    );
    check_current(
        &fixture,
        &original.hash,
        b"credential_checkpoint_mismatch\n",
    );
    let stale = fixture.run(None);
    assert_eq!(stale.0.status.code(), Some(1));
    assert_eq!(stale.0.stderr, b"credential_checkpoint_mismatch\n");
    assert!(!stale.1);
    fixture.2 = revoked.hash.clone();
    let config_before = file_state(&path);
    let checkpoint_before = file_state(&checkpoint);

    for _ in 0..2 {
        let (output, worker_started) = manage_disabled_deployment(&fixture);
        assert_eq!(
            output.status.code(),
            Some(0),
            "management failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        assert!(
            !worker_started,
            "policy-disabled packages must never invoke the worker"
        );
        let messages = startup_messages(&output.stdout);
        assert_eq!(
            messages
                .iter()
                .filter(|line| *line == "control_authenticated")
                .count(),
            1
        );
        assert!(
            messages
                .iter()
                .any(|line| line.starts_with("ready localhost:"))
        );
        assert_eq!(
            messages
                .iter()
                .filter(|line| line.starts_with("consent "))
                .count(),
            1,
            "only the new explicit runtime approval may prompt"
        );
        assert_eq!(
            messages
                .iter()
                .filter(|line| *line == "control_rejected policy_denied")
                .count(),
            2
        );
        let statuses: Vec<serde_json::Value> = messages
            .iter()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(statuses.len(), 2);
        for status in statuses {
            assert_eq!(status["application"]["state"], "disabled");
            assert_eq!(status["application"]["call_error"], "policy_denied");
        }
        assert_eq!(file_state(&path), config_before);
        assert_eq!(file_state(&checkpoint), checkpoint_before);
        assert_eq!(file_state(&orphan), orphan_before);
    }

    let expanded = publish(
        &fixture,
        &path,
        &revoked.hash,
        &original,
        OutputMode::Capture,
        true,
    );
    assert_publication(&expanded, 1, b"", b"authorization_update_not_restrictive\n");
    assert_eq!(file_state(&path), config_before);
    assert_eq!(file_state(&checkpoint), checkpoint_before);
    assert_eq!(file_state(&orphan), orphan_before);
}

#[test]
fn signed_package_binding_and_declared_scope_reject_before_consent_then_correct_material_recovers()
{
    let mut fixture = StartupDirectory::new();
    let original_payload = bootstrap_payload();
    let original = sign_policy(&fixture, &original_payload);
    let baseline: serde_json::Value = serde_json::from_str(&original_payload).unwrap();
    let mut wrong_artifact = baseline.clone();
    wrong_artifact["authorization"][0]["packageHash"] = serde_json::json!("1".repeat(64));
    let mut undeclared = baseline;
    undeclared["authorization"][0]["capabilities"] = serde_json::json!(["host.storage.read"]);
    for (candidate, error) in [
        (
            wrong_artifact,
            b"authorization_package_mismatch\n".as_slice(),
        ),
        (
            undeclared,
            b"authorization_capability_undeclared\n".as_slice(),
        ),
    ] {
        let signed = sign_policy(&fixture, &candidate.to_string());
        // Explicit fixture replacement models separately initialized deployment
        // material; ordinary restrictive publication cannot rebind a package.
        fixture.write("credentials.json", &signed.envelope, 0o600);
        fixture.write_checkpoint(&signed.hash);
        fixture.2 = signed.hash;
        check_current(&fixture, fixture.configuration_hash(), b"");
        let startup = fixture.run(None);
        assert_eq!(startup.0.status.code(), Some(1));
        assert_eq!(startup.0.stderr, error);
        assert!(!startup.1);
        let messages = startup_messages(&startup.0.stdout);
        assert!(messages.iter().any(|line| line == "control_authenticated"));
        assert!(!messages.iter().any(|line| line.starts_with("consent ")));
        fixture.write("credentials.json", &original.envelope, 0o600);
        fixture.write_checkpoint(&original.hash);
        fixture.2 = original.hash.clone();
        let recovered = fixture.run(None);
        assert_eq!(recovered.0.status.code(), Some(1));
        assert_eq!(recovered.0.stderr, b"worker_exited\n");
        assert!(recovered.1);
        fixture.reset_worker_markers();
    }
}
