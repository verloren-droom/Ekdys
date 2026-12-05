use super::*;
use ekdys_server::authorization::control::{MAX_CONTROL_REQUEST_BYTES, sign_control};

struct Attempt {
    request: String,
    output: Output,
    timed_out: bool,
    worker_started: bool,
}

fn run(fixture: &StartupDirectory, response: impl FnOnce(&str) -> Vec<u8>) -> Attempt {
    fixture.reset_worker_markers();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--serve")
        .args([
            fixture.0.join("certificate.pem").into_os_string(),
            fixture.0.join("private-key.pem").into_os_string(),
            fixture.0.join("credentials.json").into_os_string(),
            fixture.checkpoint_path().into_os_string(),
            fixture.trusted_key().into(),
            fixture.configuration_hash().into(),
            fixture.0.join("worker").into_os_string(),
            fixture.0.join("application").into_os_string(),
            fixture.0.join("extension").into_os_string(),
        ])
        .env_remove("EKDYS_SERVER_PORT")
        .stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture)
        .expect("control authentication child must launch");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut input = owner.take_stdin().unwrap();
    let request = owner.first_stdout_line(deadline).and_then(|line| {
        let line = line.ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "missing control challenge")
        })?;
        fixture_challenge(fixture, &line)
    });
    let written = match &request {
        Ok(request) => input.write_all(&response(request)),
        Err(_) => Ok(()),
    };
    drop(input);
    let (output, timed_out) = owner
        .finish_at(deadline)
        .expect("control authentication output and direct child cleanup");
    let request = request.expect("challenge must belong to this synthetic configuration");
    if let Err(error) = written {
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
    Attempt {
        request,
        output,
        timed_out,
        worker_started: fixture.0.join("worker-started").try_exists().unwrap(),
    }
}

fn approved(request: &str) -> Vec<u8> {
    let proof = sign_control(&ADMINISTRATOR_SEED, request).unwrap();
    format!("authenticate {}\nyes\nyes\nyes\nyes\n", proof.signature).into_bytes()
}

fn assert_refused(attempt: &Attempt, status: i32, error: &str) {
    assert!(!attempt.timed_out);
    assert!(!attempt.worker_started);
    assert_eq!(attempt.output.status.code(), Some(status));
    assert_eq!(attempt.output.stderr, error.as_bytes());
    assert_eq!(
        attempt.output.stdout,
        format!("control_challenge {}\n", attempt.request).as_bytes()
    );
}

fn assert_approved(attempt: &Attempt) {
    assert!(!attempt.timed_out);
    assert_eq!(attempt.output.status.code(), Some(1));
    assert_eq!(attempt.output.stderr, b"worker_exited\n");
    assert!(attempt.worker_started);
    let output = std::str::from_utf8(&attempt.output.stdout).unwrap();
    assert!(output.starts_with(&format!(
        "control_challenge {}\ncontrol_authenticated\n",
        attempt.request
    )));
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
fn control_authentication_rejects_wrong_authority_changed_transcript_and_replay_then_recovers() {
    let fixture = StartupDirectory::new();
    let normal = run(&fixture, approved);
    let wrong_key = run(&fixture, |request| {
        let proof = sign_control(&[50; 32], request).unwrap();
        format!("authenticate {}\nyes\nyes\nyes\nyes\n", proof.signature).into_bytes()
    });
    let changed_transcript = run(&fixture, |request| {
        let mut changed: serde_json::Value = serde_json::from_str(request).unwrap();
        let mut hash = changed["configurationHash"].as_str().unwrap().to_owned();
        let replacement = if hash.starts_with('0') { "1" } else { "0" };
        hash.replace_range(..1, replacement);
        changed["configurationHash"] = hash.into();
        let proof = sign_control(&ADMINISTRATOR_SEED, &changed.to_string()).unwrap();
        format!("authenticate {}\nyes\nyes\nyes\nyes\n", proof.signature).into_bytes()
    });
    let old_proof = sign_control(&ADMINISTRATOR_SEED, &normal.request).unwrap();
    let replayed = run(&fixture, |_| {
        format!("authenticate {}\nyes\nyes\nyes\nyes\n", old_proof.signature).into_bytes()
    });
    let invalid_proof = run(&fixture, |_| b"authenticate invalid\nyes\n".to_vec());
    let old_confirmation = run(&fixture, |_| b"yes\nyes\nyes\nyes\n".to_vec());
    let ended = run(&fixture, |_| Vec::new());
    let recovered = run(&fixture, approved);
    let directory = fixture.0.clone();
    drop(fixture);

    for attempt in [&normal, &recovered] {
        assert_approved(attempt);
    }
    for attempt in [&wrong_key, &changed_transcript, &replayed] {
        assert_refused(attempt, 1, "control_authentication_failed\n");
    }
    for attempt in [&invalid_proof, &old_confirmation] {
        assert_refused(attempt, 1, "invalid_control_proof\n");
    }
    assert_refused(&ended, 0, "");
    let nonces: Vec<_> = [
        &normal,
        &wrong_key,
        &changed_transcript,
        &replayed,
        &invalid_proof,
        &old_confirmation,
        &ended,
        &recovered,
    ]
    .map(|attempt| {
        serde_json::from_str::<serde_json::Value>(&attempt.request).unwrap()["nonce"]
            .as_str()
            .unwrap()
            .to_owned()
    })
    .into();
    assert_eq!(
        nonces
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        nonces.len()
    );
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn control_authentication_preserves_control_input_errors_before_initialization_and_recovers() {
    let fixture = StartupDirectory::new();
    let normal = run(&fixture, approved);
    let truncated = run(&fixture, |request| {
        let proof = sign_control(&ADMINISTRATOR_SEED, request).unwrap();
        format!("authenticate {}", proof.signature).into_bytes()
    });
    let invalid_encoding = run(&fixture, |_| b"\xff\n".to_vec());
    let overlong = run(&fixture, |_| vec![b'a'; 256]);
    let recovered = run(&fixture, approved);
    drop(fixture);

    for attempt in [&normal, &recovered] {
        assert_approved(attempt);
    }
    assert_refused(&truncated, 1, "control_truncated\n");
    assert_refused(&invalid_encoding, 1, "invalid_control\n");
    assert_refused(&overlong, 1, "control_too_large\n");
}

fn signer_input(request: &[u8]) -> Vec<u8> {
    let mut input = ADMINISTRATOR_SEED.to_vec();
    input.extend_from_slice(request);
    input
}

fn assert_signer(result: &(Output, bool), status: i32, stdout: &[u8], error: &str) {
    assert!(!result.1);
    assert_eq!(result.0.status.code(), Some(status));
    assert_eq!(result.0.stdout, stdout);
    assert_eq!(result.0.stderr, error.as_bytes());
}

#[test]
fn control_signer_bounds_requests_reports_output_failure_and_recovers_with_new_input() {
    let fixture = StartupDirectory::new();
    let challenge = run(&fixture, |_| Vec::new());
    let request = &challenge.request;
    let proof = sign_control(&ADMINISTRATOR_SEED, request).unwrap();
    let expected = format!("{}\n", serde_json::to_string(&proof).unwrap());
    let mut normal_input = signer_input(request.as_bytes());
    let normal = run_signer(
        &fixture,
        "--sign-control",
        &normal_input,
        OutputMode::Capture,
        true,
    );
    normal_input.fill(0);
    let maximum = format!(
        "{request}{}",
        " ".repeat(MAX_CONTROL_REQUEST_BYTES - request.len())
    );
    let mut boundary_input = signer_input(maximum.as_bytes());
    let boundary = run_signer(
        &fixture,
        "--sign-control",
        &boundary_input,
        OutputMode::Capture,
        true,
    );
    boundary_input.fill(0);
    let invalid = [
        (Vec::new(), true, "invalid_signing_input\n"),
        (
            ADMINISTRATOR_SEED[..31].to_vec(),
            true,
            "invalid_signing_input\n",
        ),
        (ADMINISTRATOR_SEED.to_vec(), true, "invalid_signing_input\n"),
        (
            signer_input(format!("{maximum} ").as_bytes()),
            false,
            "invalid_signing_input\n",
        ),
        (signer_input(&[0xff]), true, "invalid_signing_input\n"),
        (signer_input(b"{invalid"), true, "invalid_control_request\n"),
        (
            signer_input(format!("{request}{{}}").as_bytes()),
            true,
            "invalid_control_request\n",
        ),
        (signer_input(b"{}"), true, "invalid_control_request\n"),
    ]
    .map(|(mut input, close_input, error)| {
        let attempt = run_signer(
            &fixture,
            "--sign-control",
            &input,
            OutputMode::Capture,
            close_input,
        );
        input.fill(0);
        (attempt, error)
    });
    let mut input = signer_input(request.as_bytes());
    let regular_file = run_signer_from_file(&fixture, "--sign-control", &input);
    let disconnected = run_signer(
        &fixture,
        "--sign-control",
        &input,
        OutputMode::Disconnected,
        true,
    );
    let recovered = run_signer(
        &fixture,
        "--sign-control",
        &input,
        OutputMode::Capture,
        true,
    );
    input.fill(0);
    drop(fixture);

    assert_refused(&challenge, 0, "");
    for attempt in [&normal, &boundary, &recovered] {
        assert_signer(attempt, 0, expected.as_bytes(), "");
    }
    for (attempt, error) in invalid {
        assert_signer(&attempt, 1, b"", error);
    }
    assert!(!regular_file.1);
    assert_eq!(regular_file.0.status.code(), Some(1));
    assert!(regular_file.0.stdout.is_empty());
    assert_eq!(regular_file.0.stderr, b"signing_input_requires_pipe\n");
    assert_eq!(regular_file.2, 0);
    assert_signer(&disconnected, 1, b"", "control_io\n");
}
