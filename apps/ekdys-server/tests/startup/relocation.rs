use super::*;

struct Attempt {
    output: Output,
    timed_out: bool,
    worker_started: bool,
    worker_directory: Option<String>,
}

fn run(
    fixture: &StartupDirectory,
    executable: &Path,
    directory: &Path,
    arguments: &[OsString],
    confirmation: &[u8],
) -> Attempt {
    fixture.reset_worker_markers();
    let mut command = Command::new(executable);
    command
        .args(arguments)
        .current_dir(directory)
        .env_remove("EKDYS_SERVER_PORT")
        .stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture)
        .expect("relocated server must launch");
    let mut input = owner.take_stdin().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let authentication = authenticate_fixture(fixture, &mut owner, &mut input, deadline);
    let input_result = input.write_all(confirmation);
    drop(input);
    let (output, timed_out) = owner
        .finish_at(deadline)
        .expect("relocated child output and direct child cleanup");
    authentication.expect("relocated control challenge must match the synthetic configuration");
    if let Err(error) = input_result {
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
    let worker_directory = match fs::read_to_string(fixture.0.join("worker-directory")) {
        Ok(directory) => Some(directory),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => panic!("worker directory observation failed: {error}"),
    };
    Attempt {
        output,
        timed_out,
        worker_started: fixture.0.join("worker-started").try_exists().unwrap(),
        worker_directory,
    }
}

#[test]
fn copied_server_preserves_startup_consent_outcomes_and_explicit_package_paths() {
    let fixture = StartupDirectory::new();
    let original_directory = std::env::current_dir().unwrap();
    let deployment = fixture.0.join("deployment 'quoted'");
    let caller = fixture.0.join("caller 'quoted'");
    fs::create_dir(&deployment).unwrap();
    fs::create_dir(&caller).unwrap();
    // Shell workers also start at /; path selection remains fixed against the
    // caller before spawn, without changing either parent directory.
    let expected_worker_directory = "/\n";
    fs::copy(
        env!("CARGO_BIN_EXE_ekdys-server"),
        deployment.join("ekdys-server"),
    )
    .unwrap();
    let app = deployment.join("application");
    let extension = deployment.join("extension");
    copy_package(&fixture.0.join("application"), &app);
    copy_package(&fixture.0.join("extension"), &extension);
    let executable = Path::new("../deployment 'quoted'/ekdys-server");
    let mut application_only: Vec<OsString> = [
        "--serve",
        "../certificate.pem",
        "../private-key.pem",
        "../credentials.json",
        "../checkpoint/current.json",
        "../worker",
        "../deployment 'quoted'/application",
    ]
    .map(OsString::from)
    .into();
    application_only.insert(5, fixture.trusted_key().into());
    application_only.insert(6, fixture.configuration_hash().into());
    let mut arguments = application_only.clone();
    arguments.push("../deployment 'quoted'/extension".into());
    let approved = b"yes\nyes\nyes\nyes\n";
    let mut attempts = vec![(
        run(&fixture, executable, &caller, &arguments, approved),
        "worker_exited\n",
        1,
        4,
        true,
    )];

    let held_app = deployment.join("application-held");
    fs::rename(&app, &held_app).unwrap();
    attempts.push((
        run(&fixture, executable, &caller, &arguments, approved),
        "package_unreadable\n",
        1,
        0,
        false,
    ));
    fs::rename(held_app, &app).unwrap();
    let held_extension = deployment.join("extension-held");
    fs::rename(&extension, &held_extension).unwrap();
    attempts.push((
        run(&fixture, executable, &caller, &arguments, approved),
        "package_unreadable\n",
        1,
        0,
        false,
    ));
    fs::rename(held_extension, &extension).unwrap();

    let source_path = extension.join("plugin.js");
    let source = fs::read(&source_path).unwrap();
    let mut changed = source.clone();
    changed.extend_from_slice(b"\n// changed after relocation\n");
    fs::write(&source_path, changed).unwrap();
    attempts.push((
        run(&fixture, executable, &caller, &arguments, approved),
        "authorization_package_mismatch\n",
        1,
        0,
        false,
    ));
    fs::write(source_path, source).unwrap();
    attempts.push((
        run(&fixture, executable, &caller, &arguments, b"deny\n"),
        "application_consent_denied\n",
        1,
        1,
        false,
    ));
    attempts.push((
        run(
            &fixture,
            executable,
            &caller,
            &arguments,
            b"yes\ndeny\nyes\nyes\n",
        ),
        "worker_exited\n",
        1,
        4,
        true,
    ));
    attempts.push((
        run(
            &fixture,
            executable,
            &caller,
            &arguments,
            b"yes\ndeny\ndeny\ndeny\n",
        ),
        "worker_exited\n",
        1,
        4,
        true,
    ));
    // EOF cancels the whole startup request, including after an earlier denied
    // extension permission. A completed last line remains a decision when its
    // writer closes, so only a subsequent read of EOF may cancel startup.
    let cancellations: [(&[u8], usize); 7] = [
        (b"", 1),
        (b"yes\n", 2),
        (b"yes\nyes\n", 3),
        (b"yes\nyes\nyes\n", 4),
        (b"yes\ndeny\n", 3),
        (b"yes\nyes\ndeny\n", 4),
        (b"yes\ndeny\nyes\n", 4),
    ];
    for (confirmation, prompts) in cancellations {
        attempts.push((
            run(&fixture, executable, &caller, &arguments, confirmation),
            "",
            0,
            prompts,
            false,
        ));
    }
    let mut oversized = b"yes\n".to_vec();
    oversized.extend_from_slice(&[b'y'; 256]);
    for (confirmation, error) in [
        (b"yes\nyes".as_slice(), "control_truncated\n"),
        (b"yes\n\xff\n".as_slice(), "invalid_control\n"),
        (oversized.as_slice(), "control_too_large\n"),
    ] {
        attempts.push((
            run(&fixture, executable, &caller, &arguments, confirmation),
            error,
            1,
            2,
            false,
        ));
    }
    attempts.push((
        run(&fixture, executable, &caller, &application_only, b"yes\n"),
        "worker_exited\n",
        1,
        1,
        true,
    ));
    attempts.push((
        run(&fixture, executable, &caller, &arguments, approved),
        "worker_exited\n",
        1,
        4,
        true,
    ));

    let directory = fixture.0.clone();
    drop(fixture);
    assert_eq!(std::env::current_dir().unwrap(), original_directory);
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    // All children and temporary materials are gone before asserting against
    // old production. Retain each observed outcome in a failing test's log.
    for (index, (attempt, _, expected_status, prompts, _)) in attempts.iter().enumerate() {
        println!(
            "attempt={index} expected_status={expected_status} observed_status={:?} expected_prompts={prompts} worker_started={} stderr={:?}",
            attempt.output.status.code(),
            attempt.worker_started,
            String::from_utf8_lossy(&attempt.output.stderr)
        );
    }
    for (attempt, error, status, prompts, worker_started) in attempts {
        assert!(!attempt.timed_out, "relocated child exceeded its deadline");
        assert_eq!(attempt.output.status.code(), Some(status));
        assert_eq!(attempt.output.stderr, error.as_bytes());
        assert_eq!(attempt.worker_started, worker_started);
        assert_eq!(
            attempt.worker_directory.as_deref(),
            worker_started.then_some(expected_worker_directory)
        );
        let stdout = std::str::from_utf8(&attempt.output.stdout).unwrap();
        assert!(!stdout.contains("ready localhost:"));
        assert_eq!(
            stdout
                .lines()
                .filter(|line| line.starts_with("consent "))
                .count(),
            prompts
        );
    }
}
