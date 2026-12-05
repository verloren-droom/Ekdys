use super::*;
use ekdys_server::bootstrap::credentials::MAX_PAYLOAD_BYTES;

#[path = "revoked_configuration.rs"]
mod revoked_configuration;

fn signing_input(payload: &[u8]) -> Vec<u8> {
    let mut input = vec![37; 32];
    input.extend_from_slice(payload);
    input
}

fn sign_input(
    fixture: &StartupDirectory,
    bytes: &[u8],
    stdout: OutputMode,
    close_input: bool,
) -> Attempt {
    let (output, timed_out) = run_signer(fixture, "--sign-bootstrap", bytes, stdout, close_input);
    Attempt {
        output,
        timed_out,
        worker_started: fixture.0.join("worker-started").try_exists().unwrap(),
    }
}

fn signed_payload(fixture: &StartupDirectory, payload: &str) -> serde_json::Value {
    let mut input = signing_input(payload.as_bytes());
    let signed = sign_input(fixture, &input, OutputMode::Capture, true);
    input.fill(0);
    assert_attempt(&signed, 0, &signed.output.stdout, b"");
    let output = std::str::from_utf8(&signed.output.stdout).unwrap();
    assert_eq!(output.lines().count(), 1);
    assert!(output.ends_with('\n'));
    let proof: serde_json::Value = serde_json::from_str(output).unwrap();
    let object = proof.as_object().unwrap();
    assert_eq!(object.len(), 2);
    for (field, length) in [("publicKey", 64), ("signature", 128)] {
        let value = object[field].as_str().unwrap();
        assert_eq!(value.len(), length);
        assert!(
            value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
    }
    assert_eq!(object["publicKey"].as_str(), Some(fixture.trusted_key()));
    proof
}

#[test]
fn signed_bootstrap_detects_changed_material_before_consent_then_recovers_with_fresh_approval() {
    let fixture = StartupDirectory::new();
    let payload = bootstrap_payload();
    let proof = signed_payload(&fixture, &payload);
    let envelope = serde_json::json!({"payload":payload,"signature":proof["signature"]});
    fixture.write("credentials.json", envelope.to_string().as_bytes(), 0o600);
    let accepted = check(&fixture, None);
    let mut changed_signature = proof["signature"].as_str().unwrap().to_owned();
    let replacement = if changed_signature.starts_with('0') {
        "1"
    } else {
        "0"
    };
    changed_signature.replace_range(..1, replacement);
    let wrong_root = {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        Ed25519KeyPair::from_seed_unchecked(&[38; 32])
            .unwrap()
            .public_key()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let changes = [
        (
            Some(
                serde_json::json!({
                    "payload":payload.replace("subject:1", "subject:changed"),
                    "signature":proof["signature"]
                })
                .to_string(),
            ),
            fixture.trusted_key(),
            "bootstrap_verification_failed\n",
        ),
        (
            Some(serde_json::json!({"payload":payload,"signature":changed_signature}).to_string()),
            fixture.trusted_key(),
            "bootstrap_verification_failed\n",
        ),
        (
            Some(envelope.to_string()),
            wrong_root.as_str(),
            "bootstrap_verification_failed\n",
        ),
        (
            Some(envelope.to_string()),
            "bad-key",
            "invalid_bootstrap_key\n",
        ),
        (
            Some(payload.clone()),
            fixture.trusted_key(),
            "invalid_bootstrap\n",
        ),
        (None, fixture.trusted_key(), "file_unavailable\n"),
    ];
    let rejected = changes.map(|(document, trusted_key, expected)| {
        match document {
            Some(document) => fixture.write("credentials.json", document.as_bytes(), 0o600),
            None => fs::remove_file(fixture.0.join("credentials.json")).unwrap(),
        }
        let mut arguments = check_arguments(&fixture);
        arguments[5] = trusted_key.into();
        if trusted_key.len() == 64 {
            fixture.write_checkpoint_for(trusted_key, fixture.configuration_hash());
        }
        let checked = run(
            &fixture,
            &arguments,
            None,
            OutputMode::Capture,
            OutputMode::Capture,
        );
        let mut startup = arguments[1..].to_vec();
        startup.insert(0, "--serve".into());
        startup.extend(
            ["worker", "application", "extension"]
                .map(|name| fixture.0.join(name).into_os_string()),
        );
        let started = run(
            &fixture,
            &startup,
            None,
            OutputMode::Capture,
            OutputMode::Capture,
        );
        (checked, started, expected)
    });
    // No root means usage rejection, even when its file arguments exist.
    fixture.write("credentials.json", envelope.to_string().as_bytes(), 0o600);
    fixture.write_checkpoint(fixture.configuration_hash());
    let mut missing_root = check_arguments(&fixture);
    missing_root.remove(5);
    let missing_root = run(
        &fixture,
        &missing_root,
        None,
        OutputMode::Capture,
        OutputMode::Capture,
    );
    // A fresh signing operation repairs the actual bytes; no earlier check
    // result or approval is reused by normal startup.
    let proof = signed_payload(&fixture, &payload);
    let repaired = serde_json::json!({"payload":payload,"signature":proof["signature"]});
    fixture.write("credentials.json", repaired.to_string().as_bytes(), 0o600);
    let recovered = check(&fixture, None);
    let startup = fixture.run(None);
    let directory = fixture.0.clone();
    drop(fixture);

    for attempt in [accepted, recovered] {
        assert_attempt(&attempt, 0, b"config_ok\n", b"");
    }
    for (checked, started, expected) in rejected {
        for attempt in [checked, started] {
            assert_attempt(&attempt, 1, b"", expected.as_bytes());
        }
    }
    assert!(!missing_root.timed_out);
    assert!(!missing_root.worker_started);
    assert_eq!(missing_root.output.status.code(), Some(1));
    assert!(missing_root.output.stdout.is_empty());
    assert_usage(&missing_root.output.stderr);
    assert_eq!(startup.0.status.code(), Some(1));
    assert_eq!(startup.0.stderr, b"worker_exited\n");
    assert!(startup.1);
    assert_eq!(
        std::str::from_utf8(&startup.0.stdout)
            .unwrap()
            .lines()
            .filter(|line| line.starts_with("consent "))
            .count(),
        4
    );
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn bootstrap_signer_bounds_input_reports_output_failure_and_accepts_new_valid_calls() {
    let fixture = StartupDirectory::new();
    let payload = bootstrap_payload();
    let normal = signed_payload(&fixture, &payload);
    let mut boundary_payload = payload.clone();
    boundary_payload.push_str(&" ".repeat(MAX_PAYLOAD_BYTES - payload.len()));
    let boundary = signed_payload(&fixture, &boundary_payload);
    let mut overlong_payload = boundary_payload.into_bytes();
    overlong_payload.push(b' ');
    let invalid = [
        (Vec::new(), true, "invalid_signing_input\n"),
        (vec![37; 31], true, "invalid_signing_input\n"),
        (vec![37; 32], true, "invalid_signing_input\n"),
        (
            signing_input(&overlong_payload),
            false,
            "invalid_signing_input\n",
        ),
        (signing_input(&[0xff]), true, "invalid_signing_input\n"),
        (signing_input(b"{invalid"), true, "invalid_credentials\n"),
        (
            signing_input(format!("{payload}\n{{}}").as_bytes()),
            true,
            "invalid_credentials\n",
        ),
        (signing_input(b"null"), true, "invalid_credentials\n"),
    ]
    .map(|(mut input, close_input, expected)| {
        let attempt = sign_input(&fixture, &input, OutputMode::Capture, close_input);
        input.fill(0);
        (attempt, expected)
    });
    let mut input = signing_input(payload.as_bytes());
    let disconnected = sign_input(&fixture, &input, OutputMode::Disconnected, true);
    input.fill(0);
    let recovered = signed_payload(&fixture, &payload);
    // The exact maximum remains a valid signed configuration, not just valid
    // signer output. Outer and inner budgets therefore agree in the real CLI.
    let padded_payload = format!("{payload}{}", " ".repeat(MAX_PAYLOAD_BYTES - payload.len()));
    let envelope = serde_json::json!({"payload":padded_payload,"signature":boundary["signature"]});
    fixture.write("credentials.json", envelope.to_string().as_bytes(), 0o600);
    let mut arguments = check_arguments(&fixture);
    arguments[6] = configuration_hash(&padded_payload).into();
    fixture.write_checkpoint(arguments[6].to_str().unwrap());
    let configuration = run(
        &fixture,
        &arguments,
        None,
        OutputMode::Capture,
        OutputMode::Capture,
    );
    drop(fixture);

    assert_eq!(normal, recovered);
    for (attempt, expected) in invalid {
        assert_attempt(&attempt, 1, b"", expected.as_bytes());
    }
    assert_attempt(&disconnected, 1, b"", b"control_io\n");
    assert_attempt(&configuration, 0, b"config_ok\n", b"");
}

#[test]
fn bootstrap_signer_rejects_regular_input_without_reading_then_recovers_through_pipe() {
    let fixture = StartupDirectory::new();
    let payload = bootstrap_payload();
    let mut bytes = signing_input(payload.as_bytes());
    let (output, timed_out, position) = run_signer_from_file(&fixture, "--sign-bootstrap", &bytes);
    bytes.fill(0);
    let rejected = Attempt {
        output,
        timed_out,
        worker_started: fixture.0.join("worker-started").try_exists().unwrap(),
    };
    let _recovered = signed_payload(&fixture, &payload);
    drop(fixture);

    assert_attempt(&rejected, 1, b"", b"signing_input_requires_pipe\n");
    assert_eq!(position, 0, "rejected regular input must remain unread");
}

#[test]
fn current_configuration_pin_rejects_same_root_older_material_before_authentication_then_recovers()
{
    let mut fixture = StartupDirectory::new();
    let payload_a = bootstrap_payload();
    let proof_a = signed_payload(&fixture, &payload_a);
    let configuration_a =
        serde_json::json!({"payload":payload_a,"signature":proof_a["signature"]}).to_string();
    let payload_b = payload_a.replace(&"a".repeat(64), &"c".repeat(64));
    assert_ne!(payload_a, payload_b);
    let proof_b = signed_payload(&fixture, &payload_b);
    let configuration_b =
        serde_json::json!({"payload":payload_b,"signature":proof_b["signature"]}).to_string();
    let pin_b = configuration_hash(&payload_b);
    assert_ne!(fixture.configuration_hash(), pin_b);
    assert_eq!(proof_a["publicKey"], proof_b["publicKey"]);
    fixture.write("credentials.json", configuration_a.as_bytes(), 0o600);
    let accepted_a = check(&fixture, None);

    let attempts = [
        (
            OsString::from(pin_b.as_str()),
            "bootstrap_configuration_mismatch\n",
        ),
        (OsString::from(""), "invalid_configuration_hash\n"),
        (
            OsString::from("a".repeat(63)),
            "invalid_configuration_hash\n",
        ),
        (
            OsString::from("a".repeat(65)),
            "invalid_configuration_hash\n",
        ),
        (
            OsString::from("A".repeat(64)),
            "invalid_configuration_hash\n",
        ),
        (
            OsString::from("g".repeat(64)),
            "invalid_configuration_hash\n",
        ),
        (
            OsString::from_vec(vec![0xff]),
            "invalid_configuration_hash\n",
        ),
    ]
    .map(|(pin, error)| {
        let mut arguments = check_arguments(&fixture);
        arguments[6] = pin;
        if arguments[6].to_str().is_some_and(|pin| {
            pin.len() == 64
                && pin
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        }) {
            fixture.write_checkpoint(arguments[6].to_str().unwrap());
        }
        let precheck = run(
            &fixture,
            &arguments,
            None,
            OutputMode::Capture,
            OutputMode::Capture,
        );
        assert_eq!(
            fs::read(fixture.0.join("credentials.json")).unwrap(),
            configuration_a.as_bytes()
        );
        let mut normal = arguments[1..].to_vec();
        normal.insert(0, "--serve".into());
        normal.extend(
            ["worker", "application", "extension"]
                .map(|name| fixture.0.join(name).into_os_string()),
        );
        let normal = run(
            &fixture,
            &normal,
            None,
            OutputMode::Capture,
            OutputMode::Capture,
        );
        assert_eq!(
            fs::read(fixture.0.join("credentials.json")).unwrap(),
            configuration_a.as_bytes()
        );
        (precheck, normal, error)
    });
    let mut missing_pin = check_arguments(&fixture);
    missing_pin.pop();
    let missing_pin = run(
        &fixture,
        &missing_pin,
        None,
        OutputMode::Capture,
        OutputMode::Capture,
    );
    assert_eq!(
        fs::read(fixture.0.join("credentials.json")).unwrap(),
        configuration_a.as_bytes()
    );
    // The previous implicit startup layout is no longer an accepted mode.
    let mut old_normal = check_arguments(&fixture)[1..].to_vec();
    old_normal.pop();
    old_normal.extend(
        ["worker", "application", "extension"].map(|name| fixture.0.join(name).into_os_string()),
    );
    let old_normal = run(
        &fixture,
        &old_normal,
        None,
        OutputMode::Capture,
        OutputMode::Capture,
    );
    assert_eq!(
        fs::read(fixture.0.join("credentials.json")).unwrap(),
        configuration_a.as_bytes()
    );

    // The current pin was derived from the intended signed payload before any
    // file installation. Reading a replaced file never updates this authority.
    fixture.2 = pin_b;
    fixture.write_checkpoint(fixture.configuration_hash());
    fixture.write("credentials.json", configuration_b.as_bytes(), 0o600);
    let accepted_b = check(&fixture, None);
    let startup = fixture.run(None);
    let fresh = check(&fixture, None);
    let persisted_b = fs::read(fixture.0.join("credentials.json")).unwrap();
    let directory = fixture.0.clone();
    drop(fixture);

    for attempt in [accepted_a, accepted_b, fresh] {
        assert_attempt(&attempt, 0, b"config_ok\n", b"");
    }
    for (precheck, normal, error) in attempts {
        for attempt in [precheck, normal] {
            // Empty stdout rules out a challenge, authentication, consent or
            // ready report; the owned worker marker must also remain absent.
            assert_attempt(&attempt, 1, b"", error.as_bytes());
        }
    }
    assert!(!missing_pin.timed_out);
    assert!(!missing_pin.worker_started);
    assert_eq!(missing_pin.output.status.code(), Some(1));
    assert!(missing_pin.output.stdout.is_empty());
    assert_usage(&missing_pin.output.stderr);
    assert!(!old_normal.timed_out);
    assert!(!old_normal.worker_started);
    assert_eq!(old_normal.output.status.code(), Some(1));
    assert!(old_normal.output.stdout.is_empty());
    assert_usage(&old_normal.output.stderr);
    assert_eq!(persisted_b, configuration_b.as_bytes());
    assert_eq!(startup.0.status.code(), Some(1));
    assert_eq!(startup.0.stderr, b"worker_exited\n");
    assert!(startup.1);
    let stdout = std::str::from_utf8(&startup.0.stdout).unwrap();
    assert_eq!(
        stdout
            .lines()
            .filter(|line| line.starts_with("control_challenge "))
            .count(),
        1
    );
    assert_eq!(
        stdout
            .lines()
            .filter(|line| *line == "control_authenticated")
            .count(),
        1
    );
    assert_eq!(
        stdout
            .lines()
            .filter(|line| line.starts_with("consent "))
            .count(),
        4
    );
    assert!(!stdout.contains("ready localhost:"));
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}
