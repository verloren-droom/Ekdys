use super::*;

fn normal_arguments(check_arguments: &[OsString], fixture: &StartupDirectory) -> Vec<OsString> {
    let mut arguments = check_arguments[1..].to_vec();
    arguments.insert(0, "--serve".into());
    arguments.extend(
        ["worker", "application", "extension"].map(|name| fixture.0.join(name).into_os_string()),
    );
    arguments
}

fn check_and_start_without_authentication(
    fixture: &StartupDirectory,
    arguments: &[OsString],
) -> [Attempt; 2] {
    [arguments.to_vec(), normal_arguments(arguments, fixture)].map(|arguments| {
        run(
            fixture,
            &arguments,
            None,
            OutputMode::Capture,
            OutputMode::Capture,
        )
    })
}

fn assert_authenticated_startup(startup: &(Output, bool)) {
    assert_eq!(startup.0.status.code(), Some(1));
    assert_eq!(startup.0.stderr, b"worker_exited\n");
    assert!(
        startup.1,
        "authenticated startup must reach its owned worker"
    );
    let stdout = std::str::from_utf8(&startup.0.stdout).unwrap();
    assert!(stdout.starts_with("control_challenge "));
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
}

#[test]
fn signed_one_and_all_revoked_policies_survive_repeated_authenticated_startup_and_reject_old_pins()
{
    let mut fixture = StartupDirectory::new();
    let original: serde_json::Value = serde_json::from_str(&bootstrap_payload()).unwrap();
    let mut previous_configuration = fs::read(fixture.0.join("credentials.json")).unwrap();
    let mut completed = Vec::new();
    for targets in [&[0usize][..], &[0usize, 1usize][..]] {
        let mut policy = original.clone();
        for target in targets {
            policy["subjects"][*target]["credentialHash"] = serde_json::Value::Null;
        }
        let payload = policy.to_string();
        let expected_hash = configuration_hash(&payload);
        let proof = signed_payload(&fixture, &payload);
        let configuration =
            serde_json::json!({"payload":payload,"signature":proof["signature"]}).to_string();
        let mut arguments = check_arguments(&fixture);
        arguments[6] = expected_hash.clone().into();
        fixture.write_checkpoint(&expected_hash);
        let old_configuration = check_and_start_without_authentication(&fixture, &arguments);
        assert_eq!(
            fs::read(fixture.0.join("credentials.json")).unwrap(),
            previous_configuration
        );

        fixture.write("credentials.json", configuration.as_bytes(), 0o600);
        fixture.write_checkpoint(fixture.configuration_hash());
        let old_pin = check_and_start_without_authentication(&fixture, &check_arguments(&fixture));
        assert_eq!(
            fs::read(fixture.0.join("credentials.json")).unwrap(),
            configuration.as_bytes()
        );
        // Advance only the caller-owned expectation derived at publication,
        // never by accepting the contents of a subsequently read file.
        fixture.2 = expected_hash;
        fixture.write_checkpoint(fixture.configuration_hash());
        let accepted = check(&fixture, None);
        let first = fixture.run(None);
        let second = fixture.run(None);
        let accepted_again = check(&fixture, None);
        assert_eq!(
            fs::read(fixture.0.join("credentials.json")).unwrap(),
            configuration.as_bytes()
        );
        previous_configuration = configuration.into_bytes();
        completed.push((
            old_configuration,
            old_pin,
            accepted,
            first,
            second,
            accepted_again,
        ));
    }
    let directory = fixture.0.clone();
    drop(fixture);

    for (old_configuration, old_pin, accepted, first, second, accepted_again) in completed {
        for attempt in old_configuration.into_iter().chain(old_pin) {
            assert_attempt(&attempt, 1, b"", b"bootstrap_configuration_mismatch\n");
        }
        for attempt in [accepted, accepted_again] {
            assert_attempt(&attempt, 0, b"config_ok\n", b"");
        }
        for startup in [&first, &second] {
            assert_authenticated_startup(startup);
        }
        assert_ne!(
            first.0.stdout.split(|byte| *byte == b'\n').next(),
            second.0.stdout.split(|byte| *byte == b'\n').next()
        );
        assert_eq!(
            startup_messages(&first.0.stdout),
            startup_messages(&second.0.stdout)
        );
    }
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn revoked_configuration_requires_an_explicit_null_or_hash_and_recovers_after_schema_failures() {
    let mut fixture = StartupDirectory::new();
    let mut policy: serde_json::Value = serde_json::from_str(&bootstrap_payload()).unwrap();
    policy["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let payload = policy.to_string();
    let proof = signed_payload(&fixture, &payload);
    let configuration =
        serde_json::json!({"payload":payload,"signature":proof["signature"]}).to_string();
    fixture.2 = configuration_hash(&payload);
    fixture.write_checkpoint(fixture.configuration_hash());
    fixture.write("credentials.json", configuration.as_bytes(), 0o600);
    let accepted = check(&fixture, None);

    let mut missing = policy.clone();
    missing["subjects"][0]
        .as_object_mut()
        .unwrap()
        .remove("credentialHash");
    let mut invalid = vec![missing.to_string()];
    for value in [
        serde_json::json!(true),
        serde_json::json!(false),
        serde_json::json!(0),
        serde_json::json!({}),
        serde_json::json!([]),
        serde_json::json!("null"),
    ] {
        let mut changed = policy.clone();
        changed["subjects"][0]["credentialHash"] = value;
        invalid.push(changed.to_string());
    }
    let mut unknown = policy.clone();
    unknown["subjects"][0]["disabled"] = serde_json::json!(true);
    invalid.push(unknown.to_string());
    invalid.push(payload.replacen(
        "\"credentialHash\":null",
        "\"credentialHash\":null,\"credentialHash\":null",
        1,
    ));
    let rejected: Vec<_> = invalid
        .into_iter()
        .map(|document| {
            let mut input = signing_input(document.as_bytes());
            let signer = sign_input(&fixture, &input, OutputMode::Capture, true);
            input.fill(0);
            // A trusted signer can still produce invalid bytes outside the CLI.
            // Authenticate them with the test-only helper so startup must reject
            // the actual schema after signature and current-pin verification.
            let (signed, _) = signed_configuration(&document);
            fixture.write("credentials.json", signed.as_bytes(), 0o600);
            let mut arguments = check_arguments(&fixture);
            arguments[6] = configuration_hash(&document).into();
            fixture.write_checkpoint(arguments[6].to_str().unwrap());
            let startup = check_and_start_without_authentication(&fixture, &arguments);
            assert_eq!(
                fs::read(fixture.0.join("credentials.json")).unwrap(),
                signed.as_bytes()
            );
            (signer, startup)
        })
        .collect();
    fixture.write("credentials.json", configuration.as_bytes(), 0o600);
    fixture.write_checkpoint(fixture.configuration_hash());
    let recovered = check(&fixture, None);
    let startup = fixture.run(None);
    let directory = fixture.0.clone();
    drop(fixture);

    for attempt in [accepted, recovered] {
        assert_attempt(&attempt, 0, b"config_ok\n", b"");
    }
    for (signer, startup) in rejected {
        for attempt in std::iter::once(signer).chain(startup) {
            assert_attempt(&attempt, 1, b"", b"invalid_credentials\n");
        }
    }
    assert_authenticated_startup(&startup);
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}
