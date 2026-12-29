use super::*;

#[path = "bootstrap_signing.rs"]
mod bootstrap_signing;

#[cfg(not(feature = "sqlcipher"))]
#[test]
fn storage_reference_commands_require_the_backend_before_files_or_key_input() {
    let fixture = StartupDirectory::new();
    let output = fixture.0.join("uncreated-reference.json");
    for mode in [
        "--help-storage",
        "--prepare-storage-reference",
        "--confirm-storage-reference",
        "--update-startup-storage",
    ] {
        let mut arguments = vec![OsString::from(mode)];
        if mode != "--help-storage" {
            arguments.extend([
                output.clone().into_os_string(),
                "../data/records.db".into(),
                "69".repeat(16).into(),
                "dev.ekdys.storage".into(),
                "subject:storage".into(),
                "2".into(),
                "131072".into(),
                "1".into(),
            ]);
        }
        // The original helper holds stdin live without bytes or EOF. Backend
        // refusal must precede secret input, filesystem work and execution.
        let attempt = run(
            &fixture,
            &arguments,
            None,
            OutputMode::Capture,
            OutputMode::Capture,
        );
        assert_attempt(&attempt, 1, b"", b"storage_feature_required\n");
        assert!(!output.exists());
    }
    let help = run(
        &fixture,
        &["--help".into()],
        None,
        OutputMode::Capture,
        OutputMode::Capture,
    );
    assert_attempt(&help, 0, &help.output.stdout, b"");
    assert_usage(&help.output.stdout);
}

struct Attempt {
    output: Output,
    timed_out: bool,
    worker_started: bool,
}

fn check_arguments(fixture: &StartupDirectory) -> Vec<OsString> {
    vec![
        "--check-config".into(),
        fixture.0.join("certificate.pem").into_os_string(),
        fixture.0.join("private-key.pem").into_os_string(),
        fixture.0.join("credentials.json").into_os_string(),
        fixture.checkpoint_path().into_os_string(),
        fixture.trusted_key().into(),
        fixture.configuration_hash().into(),
    ]
}

fn run(
    fixture: &StartupDirectory,
    arguments: &[OsString],
    port: Option<&OsStr>,
    stdout: OutputMode,
    stderr: OutputMode,
) -> Attempt {
    fixture.reset_worker_markers();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command.args(arguments).stdin(Stdio::piped());
    match port {
        Some(port) => command.env("EKDYS_SERVER_PORT", port),
        None => command.env_remove("EKDYS_SERVER_PORT"),
    };
    let mut owner =
        ChildOwner::spawn(command, stdout, stderr).expect("configuration-check child must launch");
    // Keep a live writer, without bytes or EOF, until the process has exited
    // and its captured output and direct child have been reclaimed. A check
    // that accidentally starts consent must hit the original five-second bound.
    let input = owner.take_stdin().unwrap();
    let completed = owner.finish(Duration::from_secs(5));
    drop(input);
    let (output, timed_out) =
        completed.expect("configuration-check output capture and direct child cleanup");
    Attempt {
        output,
        timed_out,
        worker_started: fixture.0.join("worker-started").try_exists().unwrap(),
    }
}

fn check(fixture: &StartupDirectory, port: Option<&OsStr>) -> Attempt {
    run(
        fixture,
        &check_arguments(fixture),
        port,
        OutputMode::Capture,
        OutputMode::Capture,
    )
}

fn assert_attempt(attempt: &Attempt, status: i32, stdout: &[u8], stderr: &[u8]) {
    assert!(
        !attempt.timed_out,
        "configuration command waited for stdin or exceeded its deadline"
    );
    assert!(
        !attempt.worker_started,
        "configuration command started the application worker"
    );
    assert_eq!(attempt.output.status.code(), Some(status));
    assert_eq!(attempt.output.stdout, stdout);
    assert_eq!(attempt.output.stderr, stderr);
}

fn assert_usage(bytes: &[u8]) {
    let usage = std::str::from_utf8(bytes).unwrap();
    assert!(usage.starts_with("usage: ekdys-server "));
    assert!(bytes.len() <= 1024);
    for command in [
        "--serve",
        "--check-config",
        "--publish-credentials",
        "--reconcile-credentials",
        "--initialize-credentials",
        "--recover-credentials",
        "--sign-bootstrap",
        "--sign-control",
        "--seal-authorization",
        "--publish-authorization",
        "--recover-authorization",
        "--authorization-state",
        "--initialize-authorization-state",
        "--recover-authorization-state",
        "--archive-authorization-state",
        "--prepare-authorization-rotation",
        "--commit-authorization-rotation",
        "--transfer-authorization-archive",
        "--help-startup",
        "--startup-credentials",
    ] {
        assert_eq!(
            usage
                .split(|character: char| character.is_whitespace() || "()|[]".contains(character))
                .filter(|token| *token == command)
                .count(),
            1,
            "{usage}"
        );
    }
}

#[test]
fn startup_help_is_bounded_and_precedes_environment_files_and_secret_input() {
    let fixture = StartupDirectory::new();
    let arguments = [OsString::from("--help-startup")];
    let help = run(
        &fixture,
        &arguments,
        Some(OsStr::new("invalid-port")),
        OutputMode::Capture,
        OutputMode::Capture,
    );
    assert_attempt(&help, 0, &help.output.stdout, b"");
    assert!(help.output.stdout.len() <= 1024);
    let text = std::str::from_utf8(&help.output.stdout).unwrap();
    for command in [
        "--seal-startup-credentials",
        "--update-startup-expectations",
        "--update-startup-storage",
        "--publish-startup-storage",
        "--rewrap-startup-credentials",
        "--rewrap-startup-recovery",
        "--prepare-startup-recovery",
        "--verify-startup-recovery",
        "--recover-startup-credentials",
        "--recover-authorization-state",
    ] {
        assert_eq!(text.matches(command).count(), 1, "{text}");
    }
    assert!(text.contains("CONFIG_HASH STATE_HASH"));
    assert!(text.contains("--startup-provider PUBLIC_KEY"));
    assert!(text.contains(
        "provider192=EKDYSKEY,purpose,status,zero6,ID16,pin32,key32,nonce32,signature64"
    ));
    assert!(text.contains("purposes:startup1/storage2/state3/maintenance4/recovery5"));
    assert!(text.contains("status:ready1/locked2/missing3/unavailable4"));
    assert!(text.contains("update/publish/verify:provider192"));
    assert!(text.contains("storage update/rewrap/prepare/recover:provider192+new32"));
    assert!(text.contains("C=CONFIG CHECKPOINT"));
    assert!(text.contains("--startup-credentials FILE HASH ID STATE C OLD_HASH"));
    assert!(text.contains("state:provider192+2144hex;EOF"));
    let broken = run(
        &fixture,
        &arguments,
        Some(OsStr::new("invalid-port")),
        OutputMode::Disconnected,
        OutputMode::Capture,
    );
    assert_attempt(&broken, 1, b"", b"control_io\n");
    let bad_arguments = run(
        &fixture,
        &["--help-startup".into(), "unexpected".into()],
        Some(OsStr::new("invalid-port")),
        OutputMode::Capture,
        OutputMode::Capture,
    );
    assert_attempt(&bad_arguments, 1, b"", &bad_arguments.output.stderr);
    assert_usage(&bad_arguments.output.stderr);
    let account = run(
        &fixture,
        &["--help-account-plugins".into()],
        Some(OsStr::new("invalid-port")),
        OutputMode::Capture,
        OutputMode::Capture,
    );
    assert_attempt(&account, 0, &account.output.stdout, b"");
    let help = std::str::from_utf8(&account.output.stdout).unwrap();
    assert!(
        help.len() <= 1024 && help.contains("--plugin-account") && help.contains("--current-files")
    );
}

#[test]
fn recovery_verification_requires_explicit_trust_and_valid_selection_before_secret_input() {
    let fixture = StartupDirectory::new();
    let selection = vec![
        "--verify-startup-recovery".into(),
        fixture.0.join("missing-recovery.enc").into_os_string(),
        "a".repeat(64).into(),
        "b".repeat(32).into(),
    ];
    let mut supplied = selection.clone();
    supplied.splice(
        1..1,
        ["--startup-provider".into(), fixture.trusted_key().into()],
    );
    let mut invalid_hash = supplied.clone();
    invalid_hash[4] = "aB".repeat(32).into();
    let mut invalid_deployment = supplied;
    invalid_deployment[5] = "0".repeat(32).into();
    for (arguments, error) in [
        (selection, "startup_provider_trust_required\n"),
        (invalid_hash, "invalid_startup_credentials_hash\n"),
        (
            invalid_deployment,
            "invalid_startup_credentials_deployment\n",
        ),
        (
            vec![
                "--verify-startup-recovery".into(),
                "--startup-provider".into(),
            ],
            "invalid_startup_provider_key\n",
        ),
    ] {
        let attempt = run(
            &fixture,
            &arguments,
            Some(OsStr::new("invalid-port")),
            OutputMode::Capture,
            OutputMode::Capture,
        );
        assert_attempt(&attempt, 1, b"", error.as_bytes());
        assert!(!fixture.0.join("missing-recovery.enc").exists());
    }
}

#[test]
fn configuration_check_reloads_corrected_material_and_normal_startup_still_requires_consent() {
    let fixture = StartupDirectory::new();
    let mut original = fs::read(fixture.0.join("certificate.pem")).unwrap();
    let mut other_key = synthetic_tls(&fixture.0);
    let credentials = fs::read(fixture.0.join("credentials.json")).unwrap();
    let normal = check(&fixture, None);
    let non_unicode_port = OsString::from_vec(vec![b'0', 0xff]);
    let invalid_port = check(&fixture, Some(&non_unicode_port));
    let failures = [
        ("missing credentials", "file_unavailable\n"),
        ("credentials permissions", "secret_file_permissions\n"),
        ("credentials syntax", "invalid_bootstrap\n"),
        ("missing certificate", "tls_file_unavailable\n"),
        ("certificate syntax", "invalid_certificate\n"),
        ("private key permissions", "private_key_permissions\n"),
        ("private key syntax", "invalid_private_key\n"),
        ("mismatched private key", "tls_configuration_failed\n"),
    ]
    .map(|(fault, expected)| {
        fixture.write("credentials.json", &credentials, 0o600);
        fixture.restore_tls(&original);
        match fault {
            "missing credentials" => {
                fs::remove_file(fixture.0.join("credentials.json")).unwrap();
            }
            "credentials permissions" => {
                fs::set_permissions(
                    fixture.0.join("credentials.json"),
                    fs::Permissions::from_mode(0o644),
                )
                .unwrap();
            }
            "credentials syntax" => fixture.write("credentials.json", b"{invalid", 0o600),
            "missing certificate" => {
                fs::remove_file(fixture.0.join("certificate.pem")).unwrap();
            }
            "certificate syntax" => fixture.write("certificate.pem", b"not a certificate", 0o600),
            "private key permissions" => {
                fs::set_permissions(
                    fixture.0.join("private-key.pem"),
                    fs::Permissions::from_mode(0o644),
                )
                .unwrap();
            }
            "private key syntax" => fixture.write("private-key.pem", b"not a private key", 0o600),
            "mismatched private key" => fixture.write("private-key.pem", &other_key, 0o600),
            _ => unreachable!(),
        }
        (check(&fixture, Some(OsStr::new("0"))), fault, expected)
    });
    fixture.write("credentials.json", &credentials, 0o600);
    fixture.restore_tls(&original);
    let corrected = check(&fixture, Some(OsStr::new("65535")));
    // Normal startup remains a separate run with four explicit approvals. Its
    // owned exit7 worker fails before Net::bind, even after a successful check.
    let startup = fixture.run(None);
    let fresh = check(&fixture, Some(OsStr::new("0")));
    original.fill(0);
    other_key.fill(0);
    let directory = fixture.0.clone();
    drop(fixture);

    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    for attempt in [normal, corrected, fresh] {
        assert_attempt(&attempt, 0, b"config_ok\n", b"");
    }
    assert_attempt(&invalid_port, 1, b"", b"invalid_port\n");
    for (attempt, fault, expected) in failures {
        assert!(
            !attempt.timed_out,
            "{fault}: command waited for stdin or exceeded its deadline"
        );
        assert!(!attempt.worker_started, "{fault}: worker must not start");
        assert_eq!(attempt.output.status.code(), Some(1), "{fault}");
        assert!(
            attempt.output.stdout.is_empty(),
            "{fault}: no consent or success"
        );
        assert_eq!(attempt.output.stderr, expected.as_bytes(), "{fault}");
    }
    assert_eq!(startup.0.status.code(), Some(1));
    assert_eq!(startup.0.stderr, b"worker_exited\n");
    assert!(
        startup.1,
        "normal startup must reach its owned failing worker"
    );
    assert_eq!(
        std::str::from_utf8(&startup.0.stdout)
            .unwrap()
            .lines()
            .filter(|line| line.starts_with("consent "))
            .count(),
        4,
        "a successful check must not grant normal startup permissions"
    );
    assert!(
        !startup
            .0
            .stdout
            .windows(9)
            .any(|bytes| bytes == b"config_ok")
    );
}

#[test]
fn bootstrap_subject_configuration_rejects_old_or_ambiguous_inputs_before_execution_then_recovers()
{
    let fixture = StartupDirectory::new();
    let original = fs::read(fixture.0.join("credentials.json")).unwrap();
    let normal = check(&fixture, None);
    let hash = "a".repeat(64);
    let other = "b".repeat(64);
    let first = serde_json::json!({"id":"subject:alpha", "credentialHash":hash});
    let second = serde_json::json!({"id":"subject:beta", "credentialHash":other});
    let third = serde_json::json!({"id":"subject:gamma", "credentialHash":"c".repeat(64)});
    let valid = [
        serde_json::json!({"subjects":[first]}).to_string(),
        serde_json::json!({"subjects":[first,second,third]}).to_string(),
    ];
    let invalid = [
        format!(r#"["{hash}","{other}"]"#),
        serde_json::json!({"credentialHashes":[hash,other]}).to_string(),
        serde_json::json!({"subjects":[first,second],"credential":"synthetic"}).to_string(),
        format!(r#"{{"subjects":[{first},{second}],"subjects":[{first},{second}]}}"#),
        serde_json::json!({"subjects":[first,first]}).to_string(),
        serde_json::json!({"subjects":[first,{"id":"subject:beta","credentialHash":hash}]}).to_string(),
        serde_json::json!({"subjects":[first,{"id":"subject:beta","credentialHash":other.to_uppercase()}]}).to_string(),
        serde_json::json!({"subjects":[]}).to_string(),
        serde_json::json!({"subjects":[first,second,first]}).to_string(),
        serde_json::json!({"subjects":[first,second,{"id":"subject:gamma","credentialHash":hash}]}).to_string(),
        serde_json::json!({"subjects":[first,{"id":"plugin.id","credentialHash":other}]}).to_string(),
        format!(r#"{{"subjects":[{{"id":"subject:alpha","id":"subject:beta","credentialHash":"{hash}"}},{second}]}}"#),
        serde_json::json!({"subjects":null}).to_string(),
    ];
    let check_document = |document: String| {
        let document = match document.strip_prefix('{') {
            Some(rest) => format!(
                r#"{{"administrator":{},"authorizationState":null,"authorization":[],{}"#,
                administrator(),
                rest
            ),
            None => document,
        };
        let (signed, _) = signed_configuration(&document);
        fixture.write("credentials.json", signed.as_bytes(), 0o600);
        let mut arguments = check_arguments(&fixture);
        arguments[6] = configuration_hash(&document).into();
        fixture.write_checkpoint(arguments[6].to_str().unwrap());
        let attempt = run(
            &fixture,
            &arguments,
            None,
            OutputMode::Capture,
            OutputMode::Capture,
        );
        assert_eq!(
            fs::read(fixture.0.join("credentials.json")).unwrap(),
            signed.as_bytes()
        );
        attempt
    };
    let accepted = valid.map(check_document);
    let rejected = invalid.map(check_document);
    fixture.write("credentials.json", &original, 0o600);
    fixture.write_checkpoint(fixture.configuration_hash());
    let recovered = check(&fixture, None);
    let startup = fixture.run(None);
    drop(fixture);

    for attempt in [normal, recovered].into_iter().chain(accepted) {
        assert_attempt(&attempt, 0, b"config_ok\n", b"");
    }
    for attempt in rejected {
        assert_attempt(&attempt, 1, b"", b"invalid_credentials\n");
    }
    assert_eq!(startup.0.status.code(), Some(1));
    assert_eq!(startup.0.stderr, b"worker_exited\n");
    assert!(
        startup.1,
        "corrected configuration must reach the owned worker"
    );
}

#[test]
fn configuration_help_and_invalid_arguments_precede_environment_and_file_reads() {
    let fixture = StartupDirectory::new();
    let mut original = fs::read(fixture.0.join("certificate.pem")).unwrap();
    let credentials = fs::read(fixture.0.join("credentials.json")).unwrap();
    let normal = check(&fixture, None);
    for name in ["certificate.pem", "private-key.pem", "credentials.json"] {
        fs::remove_file(fixture.0.join(name)).unwrap();
    }
    let invalid_port = OsString::from_vec(vec![b'0', 0xff]);
    let packages_help = run(
        &fixture,
        &["--help-packages".into()],
        Some(&invalid_port),
        OutputMode::Capture,
        OutputMode::Capture,
    );
    assert_attempt(&packages_help, 0, &packages_help.output.stdout, b"");
    assert!(packages_help.output.stdout.len() <= 1024);
    let packages_text = std::str::from_utf8(&packages_help.output.stdout).unwrap();
    for token in [
        "--publish-packages",
        "--recover-packages",
        "--authorization-state",
        "FIFO",
    ] {
        assert!(packages_text.contains(token));
    }
    let broken_packages_help = run(
        &fixture,
        &["--help-packages".into()],
        Some(&invalid_port),
        OutputMode::Disconnected,
        OutputMode::Capture,
    );
    assert_attempt(&broken_packages_help, 1, b"", b"control_io\n");
    let help = run(
        &fixture,
        &["--help".into()],
        Some(&invalid_port),
        OutputMode::Capture,
        OutputMode::Capture,
    );
    let mut extra_check = check_arguments(&fixture);
    extra_check.push(fixture.0.join("worker").into_os_string());
    let invalid_arguments = [
        vec![],
        vec!["--help-packages".into(), "unexpected".into()],
        vec!["--publish-packages".into()],
        vec!["--recover-packages".into()],
        vec![
            "--unknown".into(),
            "cert".into(),
            "key".into(),
            "credentials".into(),
            "worker".into(),
            "application".into(),
        ],
        vec!["--check-config".into()],
        vec!["--check-config".into(), "cert".into(), "key".into()],
        vec![
            "--check-config".into(),
            "cert".into(),
            "key".into(),
            "credentials".into(),
            "root".into(),
            "hash".into(),
        ],
        vec![
            "--publish-credentials".into(),
            "credentials".into(),
            "root".into(),
            "old".into(),
            "new".into(),
        ],
        vec![
            "--reconcile-credentials".into(),
            "credentials".into(),
            "root".into(),
            "old".into(),
            "new".into(),
        ],
        vec![
            "--recover-credentials".into(),
            "credentials".into(),
            "root".into(),
            "old".into(),
            "new".into(),
        ],
        vec![
            "--initialize-credentials".into(),
            "credentials".into(),
            "root".into(),
            "hash".into(),
        ],
        extra_check,
        vec!["--sign-bootstrap".into(), "unexpected".into()],
        vec!["--sign-control".into(), "unexpected".into()],
        vec!["--prepare-authorization-rotation".into()],
        vec!["--commit-authorization-rotation".into()],
        vec!["--transfer-authorization-archive".into()],
        vec!["--verify-startup-recovery".into()],
        vec!["--verify-startup-recovery".into(), "recovery.enc".into()],
        vec![
            "--verify-startup-recovery".into(),
            "--startup-provider".into(),
            fixture.trusted_key().into(),
            "recovery.enc".into(),
            "a".repeat(64).into(),
        ],
        vec![
            "--verify-startup-recovery".into(),
            "--startup-provider".into(),
            fixture.trusted_key().into(),
            "recovery.enc".into(),
            "a".repeat(64).into(),
            "b".repeat(32).into(),
            "unexpected".into(),
        ],
        vec!["--help".into(), "unexpected".into()],
        vec!["cert".into(), "key".into(), "credentials".into()],
        vec![
            "cert".into(),
            "key".into(),
            "credentials".into(),
            "worker".into(),
        ],
        vec![
            "cert".into(),
            "key".into(),
            "credentials".into(),
            "trusted-key".into(),
            "configuration-hash".into(),
            "worker".into(),
            "application".into(),
            "extension".into(),
            "unexpected".into(),
        ],
    ]
    .map(|arguments| {
        run(
            &fixture,
            &arguments,
            Some(&invalid_port),
            OutputMode::Capture,
            OutputMode::Capture,
        )
    });
    fixture.write("credentials.json", &credentials, 0o600);
    fixture.restore_tls(&original);
    let recovered = check(&fixture, None);
    original.fill(0);
    drop(fixture);

    for attempt in [normal, recovered] {
        assert_attempt(&attempt, 0, b"config_ok\n", b"");
    }
    assert!(!help.timed_out);
    assert!(!help.worker_started);
    assert_eq!(help.output.status.code(), Some(0));
    assert!(help.output.stderr.is_empty());
    assert_usage(&help.output.stdout);
    for attempt in invalid_arguments {
        assert!(!attempt.timed_out);
        assert!(!attempt.worker_started);
        assert_eq!(attempt.output.status.code(), Some(1));
        assert!(attempt.output.stdout.is_empty());
        assert_usage(&attempt.output.stderr);
    }
}

#[test]
fn configuration_output_failures_keep_exit_status_explicit_and_fresh_checks_recover() {
    let fixture = StartupDirectory::new();
    let arguments = check_arguments(&fixture);
    let normal = check(&fixture, None);
    let stdout_unavailable = run(
        &fixture,
        &arguments,
        None,
        OutputMode::Disconnected,
        OutputMode::Capture,
    );
    let both_unavailable = run(
        &fixture,
        &arguments,
        None,
        OutputMode::Disconnected,
        OutputMode::Disconnected,
    );
    let stderr_unavailable = run(
        &fixture,
        &arguments,
        None,
        OutputMode::Capture,
        OutputMode::Disconnected,
    );
    let diagnostic_unavailable = run(
        &fixture,
        &arguments,
        Some(OsStr::new("65536")),
        OutputMode::Capture,
        OutputMode::Disconnected,
    );
    let help_unavailable = run(
        &fixture,
        &["--help".into()],
        None,
        OutputMode::Disconnected,
        OutputMode::Capture,
    );
    let recovered = check(&fixture, None);
    drop(fixture);

    for attempt in [normal, stderr_unavailable, recovered] {
        assert_attempt(&attempt, 0, b"config_ok\n", b"");
    }
    for attempt in [stdout_unavailable, help_unavailable] {
        assert_attempt(&attempt, 1, b"", b"control_io\n");
    }
    for attempt in [both_unavailable, diagnostic_unavailable] {
        assert_attempt(&attempt, 1, b"", b"");
    }
}
