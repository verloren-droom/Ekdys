#![cfg(unix)]

use std::{
    ffi::{OsStr, OsString},
    fs, io,
    io::Write,
    os::unix::{
        ffi::OsStringExt,
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

#[path = "startup/supervision.rs"]
mod supervision;
use supervision::{ChildOwner, OutputMode};
#[path = "../../../tests/support/peer_pki.rs"]
mod pki;

#[path = "startup/file_transfer.rs"]
mod file_transfer;

#[path = "startup/provider_fixture.rs"]
mod provider_fixture;

#[path = "startup/accounts.rs"]
mod accounts;

#[path = "startup/current.rs"]
mod current;

#[path = "startup/config_check.rs"]
mod config_check;

#[path = "startup/package_selection.rs"]
mod package_selection;

#[path = "startup/relocation.rs"]
mod relocation;

#[path = "startup/control_authentication.rs"]
mod control_authentication;

#[path = "startup/publication.rs"]
mod publication;

#[path = "startup/startup_credentials.rs"]
mod startup_credentials;

#[cfg(feature = "sqlcipher")]
#[path = "startup/storage.rs"]
mod storage;

struct StartupDirectory(PathBuf, String, String);

const ADMINISTRATOR_SEED: [u8; 32] = [49; 32];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn configuration_hash(payload: &str) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, payload.as_bytes()).as_ref())
}

fn administrator() -> serde_json::Value {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let pair = Ed25519KeyPair::from_seed_unchecked(&ADMINISTRATOR_SEED).unwrap();
    serde_json::json!({"id":"administrator:owner","publicKey":hex(pair.public_key().as_ref())})
}

fn reference_authorization() -> serde_json::Value {
    let packages = [
        (
            include_str!("../../../tests/fixtures/plugins/chat-ts/plugin.json"),
            include_str!("../../../tests/fixtures/plugins/chat-ts/plugin.js"),
        ),
        (
            include_str!("../../../tests/fixtures/plugins/autoreply-ts/plugin.json"),
            include_str!("../../../tests/fixtures/plugins/autoreply-ts/plugin.js"),
        ),
    ];
    serde_json::Value::Array(packages.map(|(manifest, source)| {
        let parsed = ekdys_core::Manifest::parse(manifest).unwrap();
        serde_json::json!({
            "id":parsed.name,
            "packageHash":ekdys_package::package_sha256(manifest, source).unwrap(),
            "capabilities":parsed.permissions.iter().map(|permission| permission.capability).collect::<Vec<_>>(),
        })
    }).into())
}

fn bootstrap_payload() -> String {
    serde_json::json!({
        "administrator":administrator(),
        "authorizationState":null,"authorization":reference_authorization(),
        "subjects":[
            {"id":"subject:1","credentialHash":"a".repeat(64)},
            {"id":"subject:2","credentialHash":"b".repeat(64)},
        ],
    })
    .to_string()
}

// Negative payload tests must pass signature verification before exercising
// strict subject parsing. This test-only signer intentionally accepts any text;
// the production signer only accepts a valid subjects payload.
fn signed_configuration(payload: &str) -> (String, String) {
    use ring::signature::{Ed25519KeyPair, KeyPair};

    let pair = Ed25519KeyPair::from_seed_unchecked(&[37; 32]).unwrap();
    let mut message = b"Ekdys bootstrap configuration\0".to_vec();
    message.extend_from_slice(payload.as_bytes());
    let signature = pair.sign(&message);
    (
        serde_json::json!({"payload":payload,"signature":hex(signature.as_ref())}).to_string(),
        hex(pair.public_key().as_ref()),
    )
}

impl StartupDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let payload = bootstrap_payload();
        let configuration_hash = configuration_hash(&payload);
        let (credentials, trusted_key) = signed_configuration(&payload);
        let directory = loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-server-startup-test-{}-{} 'quoted'",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => break Self(path, trusted_key, configuration_hash),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("startup test directory creation failed: {error}"),
            }
        };
        directory.write("credentials.json", credentials.as_bytes(), 0o600);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(directory.0.join("checkpoint"))
            .unwrap();
        let trust = ekdys_server::bootstrap::credentials::BootstrapTrust::from_hex(
            directory.trusted_key(),
            directory.configuration_hash(),
        )
        .unwrap();
        ekdys_server::bootstrap::publication::initialize_checkpoint(
            &directory.0.join("credentials.json"),
            &directory.checkpoint_path(),
            &trust,
        )
        .unwrap();
        let mut material = synthetic_tls(&directory.0);
        directory.restore_tls(&material);
        material.fill(0);
        directory.write_worker("exit 7\n");
        let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins");
        copy_package(&packages.join("chat-ts"), &directory.0.join("application"));
        copy_package(
            &packages.join("autoreply-ts"),
            &directory.0.join("extension"),
        );
        directory
    }

    fn trusted_key(&self) -> &str {
        &self.1
    }

    fn configuration_hash(&self) -> &str {
        &self.2
    }

    fn checkpoint_path(&self) -> PathBuf {
        self.0.join("checkpoint/current.json")
    }

    // Explicit synthetic state for fault fixtures, using an independently
    // retained digest. This is not a production initialization or recovery path.
    fn write_checkpoint(&self, hash: &str) {
        self.write_checkpoint_for(self.trusted_key(), hash);
    }

    fn write_checkpoint_for(&self, root: &str, hash: &str) {
        self.write(
            "checkpoint/current.json",
            serde_json::json!({"phase":"ready", "root":root, "hash":hash})
                .to_string()
                .as_bytes(),
            0o600,
        );
    }

    fn write_worker(&self, outcome: &str) {
        let marker = self.0.join("worker-started");
        let quoted_marker = format!("'{}'", marker.to_str().unwrap().replace('\'', "'\\''"));
        let worker_directory = self.0.join("worker-directory");
        let quoted_worker_directory = format!(
            "'{}'",
            worker_directory.to_str().unwrap().replace('\'', "'\\''")
        );
        self.write(
            "worker",
            format!(
                "#!/bin/sh\nprintf '%s\\n' started > {quoted_marker}\npwd > {quoted_worker_directory}\n{outcome}"
            )
            .as_bytes(),
            0o700,
        );
    }

    fn write(&self, name: &str, bytes: &[u8], mode: u32) {
        let path = self.0.join(name);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn restore_tls(&self, material: &[u8]) {
        self.write("certificate.pem", material, 0o600);
        self.write("private-key.pem", material, 0o600);
    }

    fn run(&self, port: Option<&OsStr>) -> (Output, bool) {
        self.run_with_output(port, false, false)
    }

    fn run_with_output(
        &self,
        port: Option<&OsStr>,
        broken_stdout: bool,
        broken_stderr: bool,
    ) -> (Output, bool) {
        self.run_with_worker(
            port,
            broken_stdout,
            broken_stderr,
            &self.0.join("worker"),
            None,
        )
    }

    fn run_with_worker(
        &self,
        port: Option<&OsStr>,
        broken_stdout: bool,
        broken_stderr: bool,
        worker: &Path,
        working_directory: Option<&Path>,
    ) -> (Output, bool) {
        self.reset_worker_markers();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command
            .arg("--serve")
            .arg(self.0.join("certificate.pem"))
            .arg(self.0.join("private-key.pem"))
            .arg(self.0.join("credentials.json"))
            .arg(self.checkpoint_path())
            .arg(self.trusted_key())
            .arg(self.configuration_hash())
            .arg(worker)
            .arg(self.0.join("application"))
            .arg(self.0.join("extension"))
            .stdin(Stdio::piped());
        if let Some(directory) = working_directory {
            command.current_dir(directory);
        }
        match port {
            Some(port) => command.env("EKDYS_SERVER_PORT", port),
            None => command.env_remove("EKDYS_SERVER_PORT"),
        };
        let mut owner = ChildOwner::spawn(
            command,
            if broken_stdout {
                OutputMode::Disconnected
            } else {
                OutputMode::Capture
            },
            if broken_stderr {
                OutputMode::Disconnected
            } else {
                OutputMode::Capture
            },
        )
        .expect("startup child must launch");
        let mut input = owner.take_stdin().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let authentication = authenticate_fixture(self, &mut owner, &mut input, deadline);
        let input_result = input.write_all(b"yes\nyes\nyes\nyes\n");
        drop(input);
        let (output, timed_out) = owner
            .finish_at(deadline)
            .expect("startup output capture and direct child cleanup");
        authentication.expect("startup challenge must match the owned synthetic configuration");
        let worker_started = self.0.join("worker-started").try_exists().unwrap();
        if let Err(error) = input_result {
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
        assert!(
            !timed_out,
            "startup child exceeded its five-second deadline"
        );
        if output.stderr.starts_with(b"worker_deadline_exceeded\n") {
            let directory_marker = self
                .0
                .join("worker-directory")
                .try_exists()
                .expect("worker directory marker observation must succeed");
            // These post-cleanup markers show reached steps, not their state
            // at the exact worker deadline or the cause of a missing marker.
            eprintln!(
                "fixture_worker_deadline started_marker={worker_started} directory_marker={directory_marker} observed_after_cleanup=true"
            );
        }
        assert!(!String::from_utf8_lossy(&output.stdout).contains("ready localhost:"));
        (output, worker_started)
    }

    fn reset_worker_markers(&self) {
        for name in ["worker-started", "worker-directory", "worker.pid"] {
            match fs::remove_file(self.0.join(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => panic!("worker marker reset failed: {error}"),
            }
        }
    }
}

fn fixture_challenge(fixture: &StartupDirectory, line: &[u8]) -> io::Result<String> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid fixture control challenge",
        )
    };
    let request = std::str::from_utf8(line)
        .map_err(|_| invalid())?
        .strip_prefix("control_challenge ")
        .and_then(|value| value.strip_suffix('\n'))
        .ok_or_else(invalid)?;
    let value = ekdys_core::parse_json(request).map_err(|_| invalid())?;
    let fields = value.as_object().ok_or_else(invalid)?;
    if fields.len() != 3
        || fields
            .get("administrator")
            .and_then(serde_json::Value::as_str)
            != Some("administrator:owner")
    {
        return Err(invalid());
    }
    for name in ["nonce", "configurationHash"] {
        let value = fields
            .get(name)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(invalid)?;
        if value.len() != 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid());
        }
    }
    let raw = fs::read_to_string(fixture.0.join("credentials.json"))?;
    let envelope: serde_json::Value = serde_json::from_str(&raw).map_err(|_| invalid())?;
    let payload = envelope["payload"].as_str().ok_or_else(invalid)?;
    let configuration: serde_json::Value = serde_json::from_str(payload).map_err(|_| invalid())?;
    if configuration["administrator"] != administrator() {
        return Err(invalid());
    }
    let hash = ring::digest::digest(&ring::digest::SHA256, payload.as_bytes());
    if fields["configurationHash"].as_str() != Some(hex(hash.as_ref()).as_str()) {
        return Err(invalid());
    }
    Ok(request.to_owned())
}

fn startup_messages(bytes: &[u8]) -> Vec<String> {
    std::str::from_utf8(bytes)
        .unwrap()
        .lines()
        .filter(|line| !line.starts_with("control_challenge "))
        .map(str::to_owned)
        .collect()
}

fn authenticate_fixture(
    fixture: &StartupDirectory,
    owner: &mut ChildOwner,
    input: &mut impl Write,
    deadline: Instant,
) -> io::Result<()> {
    if let Some(line) = owner.first_stdout_line(deadline)? {
        let request = fixture_challenge(fixture, &line)?;
        let proof =
            ekdys_server::authorization::control::sign_control(&ADMINISTRATOR_SEED, &request)
                .map_err(io::Error::other)?;
        input.write_all(format!("authenticate {}\n", proof.signature).as_bytes())?;
    }
    Ok(())
}

fn run_signer(
    fixture: &StartupDirectory,
    mode: &str,
    bytes: &[u8],
    stdout: OutputMode,
    close_input: bool,
) -> (Output, bool) {
    fixture.reset_worker_markers();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg(mode)
        .env("EKDYS_SERVER_PORT", "invalid-port")
        .stdin(Stdio::piped());
    let mut owner =
        ChildOwner::spawn(command, stdout, OutputMode::Capture).expect("signer must launch");
    let mut input = owner.take_stdin().unwrap();
    let written = input.write_all(bytes);
    // Keep the oversized sender alive to prove rejection at the read budget.
    let live_input = if close_input {
        drop(input);
        None
    } else {
        Some(input)
    };
    let completed = owner.finish(Duration::from_secs(5));
    drop(live_input);
    let result = completed.expect("signer output and direct child cleanup");
    assert!(!fixture.0.join("worker-started").try_exists().unwrap());
    if let Err(error) = written {
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
    result
}

fn run_signer_from_file(
    fixture: &StartupDirectory,
    mode: &str,
    bytes: &[u8],
) -> (Output, bool, u64) {
    use std::io::Seek;

    // Only a public synthetic seed is written in this negative source fixture.
    fixture.write("public-signing-input.fixture", bytes, 0o600);
    let path = fixture.0.join("public-signing-input.fixture");
    let input = fs::File::open(&path).unwrap();
    // The shared file offset proves rejection before consuming any body bytes.
    let mut observer = input.try_clone().unwrap();
    fixture.reset_worker_markers();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg(mode)
        .env("EKDYS_SERVER_PORT", "invalid-port")
        .stdin(Stdio::from(input));
    let owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture)
        .expect("signer with regular input must launch");
    let (output, timed_out) = owner
        .finish(Duration::from_secs(5))
        .expect("regular-input signer output and direct child cleanup");
    let position = observer.stream_position().unwrap();
    drop(observer);
    fs::remove_file(path).unwrap();
    assert!(!fixture.0.join("worker-started").try_exists().unwrap());
    (output, timed_out, position)
}

fn copy_package(source: &Path, destination: &Path) {
    fs::create_dir(destination).unwrap();
    for name in ["plugin.json", "plugin.js"] {
        fs::copy(source.join(name), destination.join(name)).unwrap();
    }
}

impl Drop for StartupDirectory {
    fn drop(&mut self) {
        let cleanup = fs::remove_dir_all(&self.0);
        if !thread::panicking() {
            cleanup.expect("startup test directory cleanup failed");
        }
    }
}

fn synthetic_tls(directory: &Path) -> Vec<u8> {
    let key = directory.join("generated-private-key.pem");
    let certificate = directory.join("generated-certificate.pem");
    for path in [&key, &certificate] {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap();
    }
    let mut command = Command::new("openssl");
    command
        .args([
            "req",
            "-config",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/tls/openssl.cnf"
            ),
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-pkeyopt",
            "ec_param_enc:named_curve",
            "-nodes",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=DNS:localhost",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "keyUsage=critical,digitalSignature",
            "-addext",
            "extendedKeyUsage=serverAuth",
            "-days",
            "1",
        ])
        .arg("-keyout")
        .arg(&key)
        .arg("-out")
        .arg(&certificate)
        .stdin(Stdio::null());
    let owner = ChildOwner::spawn(command, OutputMode::Discard, OutputMode::Discard)
        .expect("OpenSSL test prerequisite");
    let (output, timed_out) = owner
        .finish(Duration::from_secs(10))
        .expect("OpenSSL direct child cleanup");
    let key_bytes = fs::read(&key);
    let certificate_bytes = fs::read(&certificate);
    fs::remove_file(key).unwrap();
    fs::remove_file(certificate).unwrap();
    assert!(!timed_out, "OpenSSL synthetic certificate deadline");
    assert!(
        output.status.success(),
        "OpenSSL synthetic certificate failed"
    );
    let mut material = key_bytes.unwrap();
    material.extend_from_slice(&certificate_bytes.unwrap());
    material
}

fn signal_worker(pid: u32, signal: &str) -> io::Result<bool> {
    let mut child = supervision::launch(|| {
        Command::new("/bin/kill")
            .arg(signal)
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    })?;
    Ok(child.wait()?.success())
}

struct StoppedWorker<'a> {
    pid_file: &'a Path,
    active: bool,
}

impl<'a> StoppedWorker<'a> {
    fn new(pid_file: &'a Path) -> Self {
        Self {
            pid_file,
            active: true,
        }
    }

    fn observe_and_rescue(&mut self) -> io::Result<bool> {
        let pid = fs::read_to_string(self.pid_file)?
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|pid| *pid > 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid test worker PID"))?;
        let present_after_host = signal_worker(pid, "-0")?;
        if present_after_host {
            if !signal_worker(pid, "-KILL")? {
                return Err(io::Error::other("test worker rescue failed"));
            }
            let deadline = Instant::now() + Duration::from_secs(1);
            while signal_worker(pid, "-0")? {
                if Instant::now() >= deadline {
                    return Err(io::Error::other("test worker remained after rescue"));
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
        self.active = false;
        Ok(present_after_host)
    }
}

impl Drop for StoppedWorker<'_> {
    fn drop(&mut self) {
        if self.active {
            // Only this test's recorded direct worker can need emergency
            // cleanup. Normal paths retain and assert the original observation.
            let _ = self.observe_and_rescue();
        }
    }
}

#[test]
fn invalid_port_stops_before_consent_or_worker_and_valid_configuration_recovers() {
    let fixture = StartupDirectory::new();
    let credentials = fs::read(fixture.0.join("credentials.json")).unwrap();
    for port in [
        None,
        Some(OsStr::new("0")),
        Some(OsStr::new("+1")),
        Some(OsStr::new("65535")),
    ] {
        let (output, worker_started) = fixture.run(port);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            output.stderr,
            b"worker_exited\n",
            "worker_started={worker_started}, stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .filter(|line| line.starts_with("consent "))
                .count(),
            4
        );
        assert!(
            worker_started,
            "valid port must reach the owned failing worker"
        );
    }
    let non_unicode = OsString::from_vec(vec![b'0', 0xff]);
    for port in [
        non_unicode,
        "".into(),
        "not-a-port".into(),
        "-1".into(),
        "65536".into(),
        "4294967296".into(),
        " 0".into(),
        "0 ".into(),
    ] {
        let (output, worker_started) = fixture.run(Some(&port));
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "invalid_port\n",
            "invalid port {port:?} must be rejected before startup work"
        );
        assert!(
            !String::from_utf8(output.stdout)
                .unwrap()
                .contains("consent ")
        );
        assert!(!worker_started, "invalid port must not start the worker");
    }
    fs::remove_file(fixture.0.join("credentials.json")).unwrap();
    let (output, worker_started) = fixture.run(Some(OsStr::new("65536")));
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8(output.stderr).unwrap(), "invalid_port\n");
    assert!(
        !String::from_utf8(output.stdout)
            .unwrap()
            .contains("consent ")
    );
    assert!(
        !worker_started,
        "invalid port must fail before missing credentials are read"
    );
    fixture.write("credentials.json", &credentials, 0o600);
    let (output, worker_started) = fixture.run(Some(OsStr::new("0")));
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        output.stderr,
        b"worker_exited\n",
        "worker_started={worker_started}, stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        worker_started,
        "correcting the port must restore normal startup ordering"
    );
    let directory = fixture.0.clone();
    drop(fixture);
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn unavailable_output_keeps_startup_failures_explicit_and_fresh_attempts_recover() {
    let fixture = StartupDirectory::new();
    // Collect and reap every attempt before checking a regression. The worker
    // always exits before Net::bind, so recovery means reaching that same stage.
    let normal = fixture.run(None);
    let invalid = fixture.run(Some(OsStr::new("65536")));
    let invalid_diagnostic = fixture.run_with_output(Some(OsStr::new("65536")), false, true);
    let unavailable_stdout = fixture.run_with_output(None, true, false);
    let unavailable_both = fixture.run_with_output(None, true, true);
    let worker_diagnostic = fixture.run_with_output(None, false, true);
    let recovered = fixture.run(None);

    assert_eq!(
        invalid_diagnostic.0.status.code(),
        Some(1),
        "an unavailable diagnostic must preserve the invalid-port failure exit code"
    );
    assert!(invalid_diagnostic.0.stdout.is_empty());
    assert!(!invalid_diagnostic.1);
    assert_eq!(invalid.0.status.code(), Some(1));
    assert_eq!(invalid.0.stderr, b"invalid_port\n");
    assert!(invalid.0.stdout.is_empty());
    assert!(!invalid.1);

    assert_eq!(unavailable_stdout.0.status.code(), Some(1));
    assert_eq!(unavailable_stdout.0.stderr, b"control_io\n");
    assert!(!unavailable_stdout.1);
    assert_eq!(unavailable_both.0.status.code(), Some(1));
    assert!(!unavailable_both.1);

    assert_eq!(worker_diagnostic.0.status.code(), Some(1));
    assert_eq!(
        startup_messages(&worker_diagnostic.0.stdout),
        startup_messages(&normal.0.stdout)
    );
    assert!(worker_diagnostic.1);
    for (output, worker_started) in [normal, recovered] {
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            output.stderr,
            b"worker_exited\n",
            "worker_started={worker_started}, stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .filter(|line| line.starts_with("consent "))
                .count(),
            4
        );
        assert!(worker_started);
    }
    let directory = fixture.0.clone();
    drop(fixture);
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn worker_paths_use_the_callers_directory_and_corrected_paths_recover() {
    let fixture = StartupDirectory::new();
    let caller_directory = std::env::current_dir().unwrap();
    // The launcher sets / before exec, even for a shell substitute. Worker
    // path resolution still belongs to the caller's original directory.
    let expected_worker_directory = "/\n";
    let absolute = fixture.0.join("worker");
    let cases = [
        (absolute.as_path(), "worker_exited\n", true),
        (Path::new("./worker"), "worker_exited\n", true),
        (Path::new("worker"), "worker_exited\n", true),
        (Path::new("./missing-worker"), "worker_spawn\n", false),
        (Path::new(""), "worker_spawn\n", false),
        (Path::new("./worker"), "worker_exited\n", true),
    ];
    // Reap every attempt before checking relative-path behavior, including on
    // old production. Each worker exits before any listener can be created.
    let completed = cases.map(|(worker, expected, expected_started)| {
        let result = fixture.run_with_worker(None, false, false, worker, Some(&fixture.0));
        (
            result,
            fs::read_to_string(fixture.0.join("worker-directory")),
            worker.to_path_buf(),
            expected,
            expected_started,
        )
    });
    let directory = fixture.0.clone();
    drop(fixture);
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(std::env::current_dir().unwrap(), caller_directory);
    for ((output, worker_started), worker_directory, worker, expected, expected_started) in
        completed
    {
        assert_eq!(output.status.code(), Some(1), "worker path {worker:?}");
        let diagnostic = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            diagnostic, expected,
            "worker path {worker:?}, worker_started={worker_started}, stderr={diagnostic}"
        );
        assert_eq!(
            worker_started, expected_started,
            "worker path {worker:?}, stderr={diagnostic}"
        );
        if expected_started {
            assert_eq!(
                worker_directory.unwrap(),
                expected_worker_directory,
                "worker path {worker:?}"
            );
        } else {
            assert_eq!(
                worker_directory.unwrap_err().kind(),
                io::ErrorKind::NotFound,
                "worker path {worker:?}"
            );
        }
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .filter(|line| line.starts_with("consent "))
                .count(),
            4,
            "worker path {worker:?} must follow the existing consent flow"
        );
    }
}

#[test]
fn invalid_tls_stops_before_consent_or_worker_and_valid_material_recovers() {
    let fixture = StartupDirectory::new();
    let mut original = fs::read(fixture.0.join("certificate.pem")).unwrap();
    let mut other_key = synthetic_tls(&fixture.0);
    let normal = fixture.run(None);
    let failures = [
        ("missing certificate", "tls_file_unavailable\n"),
        ("invalid certificate", "invalid_certificate\n"),
        ("invalid private key", "invalid_private_key\n"),
        ("private key permissions", "private_key_permissions\n"),
        ("mismatched private key", "tls_configuration_failed\n"),
    ]
    .map(|(fault, expected)| {
        fixture.restore_tls(&original);
        match fault {
            "missing certificate" => fs::remove_file(fixture.0.join("certificate.pem")).unwrap(),
            "invalid certificate" => {
                fixture.write("certificate.pem", b"not a PEM certificate", 0o600);
            }
            "invalid private key" => {
                fixture.write("private-key.pem", b"not a PEM private key", 0o600);
            }
            "private key permissions" => {
                fs::set_permissions(
                    fixture.0.join("private-key.pem"),
                    fs::Permissions::from_mode(0o644),
                )
                .unwrap();
            }
            "mismatched private key" => fixture.write("private-key.pem", &other_key, 0o600),
            _ => unreachable!(),
        }
        (fixture.run(None), fault, expected)
    });
    fixture.restore_tls(&original);
    let recovered = fixture.run(None);
    original.fill(0);
    other_key.fill(0);
    let directory = fixture.0.clone();
    drop(fixture);
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    // Every CLI and the temporary materials are released before checking the
    // preflight boundary, including against the old startup ordering.
    for (output, worker_started) in [normal, recovered] {
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            output.stderr,
            b"worker_exited\n",
            "worker_started={worker_started}, stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(worker_started);
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .filter(|line| line.starts_with("consent "))
                .count(),
            4
        );
    }
    for ((output, worker_started), fault, expected) in failures {
        assert_eq!(output.status.code(), Some(1), "{fault}");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            expected,
            "{fault}"
        );
        assert!(output.stdout.is_empty(), "{fault} must not request consent");
        assert!(!worker_started, "{fault} must not start the worker");
    }
}

#[test]
fn startup_deadline_report_survives_cleanup_and_broken_diagnostics_then_recovers() {
    let fixture = StartupDirectory::new();
    let normal = fixture.run(None);
    let pid_file = fixture.0.join("worker.pid");
    let quoted_pid = format!("'{}'", pid_file.to_str().unwrap().replace('\'', "'\\''"));
    fixture.write_worker(&format!(
        "printf '%s\\n' \"$$\" > {quoted_pid}\nkill -STOP \"$$\"\nexit 7\n"
    ));
    let probe_available = signal_worker(std::process::id(), "-0");
    let mut stopped_owner = StoppedWorker::new(&pid_file);
    let deadline = fixture.run(None);
    let deadline_worker = stopped_owner.observe_and_rescue();
    drop(stopped_owner);
    let mut stopped_owner = StoppedWorker::new(&pid_file);
    let broken_diagnostic = fixture.run_with_output(None, false, true);
    let broken_diagnostic_worker = stopped_owner.observe_and_rescue();
    drop(stopped_owner);
    fixture.write_worker("exit 7\n");
    let recovered = fixture.run(None);
    let directory = fixture.0.clone();
    drop(fixture);
    assert_eq!(
        fs::symlink_metadata(directory).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    // The STOP fault is deliberate. It does not reproduce or explain an
    // intermittent deadline in the ordinary exit7 startup fixture.
    assert!(
        probe_available.unwrap(),
        "worker signal probe must be available"
    );
    assert!(
        !deadline_worker.unwrap(),
        "deadline left its direct worker present"
    );
    assert!(
        !broken_diagnostic_worker.unwrap(),
        "closed diagnostics left the direct worker present"
    );
    assert_eq!(
        startup_messages(&normal.0.stdout),
        startup_messages(&deadline.0.stdout)
    );
    assert_eq!(
        startup_messages(&normal.0.stdout),
        startup_messages(&broken_diagnostic.0.stdout)
    );
    for (output, worker_started) in [&normal, &recovered] {
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            output.stderr,
            b"worker_exited\n",
            "worker_started={worker_started}, stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(*worker_started);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| line.starts_with("consent "))
                .count(),
            4
        );
    }
    assert_eq!(broken_diagnostic.0.status.code(), Some(1));
    assert!(broken_diagnostic.1);
    assert_eq!(deadline.0.status.code(), Some(1));
    assert!(deadline.1);
    let diagnostic = String::from_utf8(deadline.0.stderr).unwrap();
    let mut lines = diagnostic.lines();
    assert_eq!(lines.next(), Some("worker_deadline_exceeded"));
    let report = lines
        .next()
        .and_then(|line| line.strip_prefix("worker_deadline "))
        .expect("worker deadline must retain its bounded progress report");
    assert!(lines.next().is_none());
    let report: serde_json::Value = serde_json::from_str(report).unwrap();
    let fields = report.as_object().unwrap();
    assert_eq!(
        fields
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        [
            "stage",
            "elapsed_ms",
            "spawn_started_ms",
            "spawn_finished_ms",
            "request_frame_bytes",
            "request_written",
            "response_received",
            "response_frame_bytes",
            "response_eof",
            "worker_exited",
        ]
        .into_iter()
        .collect()
    );
    assert_eq!(report["stage"], "exchange");
    let elapsed_ms = report["elapsed_ms"].as_u64().unwrap();
    let spawn_started_ms = report["spawn_started_ms"].as_u64().unwrap();
    let spawn_finished_ms = report["spawn_finished_ms"].as_u64().unwrap();
    assert!(spawn_started_ms <= spawn_finished_ms);
    assert!(spawn_finished_ms <= elapsed_ms);
    let frame_bytes = report["request_frame_bytes"].as_u64().unwrap();
    assert!(frame_bytes > 4);
    assert!(report["request_written"].as_u64().unwrap() <= frame_bytes);
    assert_eq!(report["response_received"], 0);
    assert!(report["response_frame_bytes"].is_null());
    assert_eq!(report["response_eof"], false);
    assert_eq!(report["worker_exited"], false);
}
