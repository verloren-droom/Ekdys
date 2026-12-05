use super::*;
use ekdys_server::{
    bootstrap::credentials::BootstrapTrust, bootstrap::publication::initialize_checkpoint,
};
use std::os::unix::fs::MetadataExt;

struct Selection {
    configuration: PathBuf,
    checkpoint: PathBuf,
    hash: String,
}

impl Selection {
    fn prepare(fixture: &StartupDirectory, name: &str, policy: &serde_json::Value) -> Self {
        let payload = policy.to_string();
        let hash = configuration_hash(&payload);
        let (envelope, root) = signed_configuration(&payload);
        assert_eq!(root, fixture.trusted_key());
        let configuration = format!("{name}.json");
        fixture.write(&configuration, envelope.as_bytes(), 0o600);
        let checkpoint_directory = fixture.0.join(format!("{name}-checkpoint"));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&checkpoint_directory)
            .unwrap();
        let configuration = fixture.0.join(configuration);
        let checkpoint = checkpoint_directory.join("current.json");
        initialize_checkpoint(
            &configuration,
            &checkpoint,
            &BootstrapTrust::from_hex(&root, &hash).unwrap(),
        )
        .unwrap();
        Self {
            configuration,
            checkpoint,
            hash,
        }
    }

    fn command(&self, fixture: &StartupDirectory, mode: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command
            .arg(mode)
            .arg(fixture.0.join("certificate.pem"))
            .arg(fixture.0.join("private-key.pem"))
            .arg(&self.configuration)
            .arg(&self.checkpoint)
            .arg(fixture.trusted_key())
            .arg(&self.hash)
            .env_remove("EKDYS_SERVER_PORT")
            .stdin(Stdio::piped());
        command
    }

    fn check(
        &self,
        fixture: &StartupDirectory,
        packages: Option<(&Path, Option<&Path>)>,
        status: i32,
        stdout: &[u8],
        stderr: &[u8],
    ) {
        let mut command = self.command(fixture, "--check-config");
        if let Some((app, extension)) = packages {
            command.arg("--packages").arg(app).args(extension);
        }
        let mut owner =
            ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
        // A live pipe catches any accidental request for control proof or consent.
        let input = owner.take_stdin().unwrap();
        let (output, timed_out) = owner.finish(Duration::from_secs(5)).unwrap();
        drop(input);
        assert!(!timed_out);
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        assert_eq!(output.stdout, stdout);
        assert_eq!(output.stderr, stderr);
        assert!(!fixture.0.join("worker-started").exists());
    }

    fn serve(
        &self,
        fixture: &StartupDirectory,
        app: &Path,
        extension: &Path,
        consent: &[u8],
    ) -> Output {
        let mut command = self.command(fixture, "--serve");
        command
            .arg(fixture.0.join("worker"))
            .arg(app)
            .arg(extension);
        let mut owner =
            ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
        let mut input = owner.take_stdin().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let first = owner.first_stdout_line(deadline).unwrap().unwrap();
        let challenge = std::str::from_utf8(&first)
            .unwrap()
            .strip_prefix("control_challenge ")
            .and_then(|line| line.strip_suffix('\n'))
            .unwrap();
        let request = ekdys_core::parse_json(challenge).unwrap();
        assert_eq!(
            request["configurationHash"].as_str(),
            Some(self.hash.as_str())
        );
        let proof =
            ekdys_server::authorization::control::sign_control(&ADMINISTRATOR_SEED, challenge)
                .unwrap();
        input
            .write_all(format!("authenticate {}\n", proof.signature).as_bytes())
            .unwrap();
        input.write_all(consent).unwrap();
        drop(input);
        let (output, timed_out) = owner.finish_at(deadline).unwrap();
        assert!(!timed_out);
        output
    }

    fn files(&self) -> [(Vec<u8>, u64, std::time::SystemTime); 2] {
        [&self.configuration, &self.checkpoint].map(|path| {
            let metadata = fs::metadata(path).unwrap();
            (
                fs::read(path).unwrap(),
                metadata.ino(),
                metadata.modified().unwrap(),
            )
        })
    }
}

#[test]
fn package_selection_is_read_only_and_startup_checks_candidate_before_fresh_consent() {
    let fixture = StartupDirectory::new();
    let application = fixture.0.join("application");
    let extension = fixture.0.join("extension");
    let tampered = fixture.0.join("tampered");
    copy_package(&extension, &tampered);
    let mut source = fs::read(tampered.join("plugin.js")).unwrap();
    source.extend_from_slice(b"\n// changed after review\n");
    fixture.write("tampered/plugin.js", &source, 0o600);

    let full: serde_json::Value = serde_json::from_str(&bootstrap_payload()).unwrap();
    let mut app_only = full.clone();
    app_only["authorization"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    let original = Selection::prepare(&fixture, "original", &app_only);
    let candidate = Selection::prepare(&fixture, "candidate", &full);
    let original_files = original.files();
    let candidate_files = candidate.files();
    original.check(&fixture, None, 0, b"config_ok\n", b"");
    original.check(
        &fixture,
        Some((&application, None)),
        0,
        b"packages_ok\n",
        b"",
    );
    original.check(
        &fixture,
        Some((&application, Some(&extension))),
        1,
        b"",
        b"policy_denied\n",
    );

    let mut wrong = full.clone();
    wrong["authorization"][1]["packageHash"] = serde_json::json!("1".repeat(64));
    let wrong = Selection::prepare(&fixture, "wrong-artifact", &wrong);
    let mut undeclared = full.clone();
    undeclared["authorization"][1]["capabilities"] = serde_json::json!(["host.echo"]);
    let undeclared = Selection::prepare(&fixture, "undeclared-capability", &undeclared);
    for (selection, selected, diagnostic) in [
        (&candidate, &tampered, "authorization_package_mismatch\n"),
        (&wrong, &extension, "authorization_package_mismatch\n"),
        (
            &undeclared,
            &extension,
            "authorization_capability_undeclared\n",
        ),
    ] {
        let before = selection.files();
        selection.check(
            &fixture,
            Some((&application, Some(selected))),
            1,
            b"",
            diagnostic.as_bytes(),
        );
        let refused = selection.serve(&fixture, &application, selected, b"");
        assert_eq!(refused.status.code(), Some(1));
        assert_eq!(refused.stderr, diagnostic.as_bytes());
        assert_eq!(startup_messages(&refused.stdout), ["control_authenticated"]);
        assert!(!fixture.0.join("worker-started").exists());
        assert_eq!(selection.files(), before);
    }

    candidate.check(
        &fixture,
        Some((&application, Some(&extension))),
        0,
        b"packages_ok\n",
        b"",
    );
    let waiting = candidate.serve(&fixture, &application, &extension, b"yes\n");
    assert_eq!(waiting.status.code(), Some(0));
    assert!(waiting.stderr.is_empty());
    let waiting = startup_messages(&waiting.stdout);
    assert_eq!(waiting.len(), 3);
    assert_eq!(waiting[0], "control_authenticated");
    assert!(waiting[1].starts_with("consent dev.ekdys.chat host.app.handle "));
    assert!(waiting[2].starts_with("consent dev.ekdys.autoreply host.event.subscribe "));
    assert!(!fixture.0.join("worker-started").exists());

    let approved = candidate.serve(&fixture, &application, &extension, b"yes\nyes\nyes\nyes\n");
    assert_eq!(approved.status.code(), Some(1));
    assert_eq!(approved.stderr, b"worker_exited\n");
    let messages = startup_messages(&approved.stdout);
    assert_eq!(
        messages
            .iter()
            .filter(|line| line.starts_with("consent "))
            .count(),
        4
    );
    assert!(fixture.0.join("worker-started").exists());
    fixture.reset_worker_markers();
    original.check(
        &fixture,
        Some((&application, None)),
        0,
        b"packages_ok\n",
        b"",
    );
    assert_eq!(original.files(), original_files);
    assert_eq!(candidate.files(), candidate_files);
}
