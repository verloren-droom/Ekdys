use super::*;
use ekdys_server::{
    authorization::sealed::AuthorizationKey,
    authorization::state::{AuthorizationStateStore, PermissionKey},
    bootstrap::credentials::{BootstrapConfiguration, BootstrapTrust},
};
use zeroize::Zeroizing;

const KEY: [u8; 32] = [101; 32];

struct Deployment {
    fixture: StartupDirectory,
    original: Policy,
    payload: serde_json::Value,
    state: PathBuf,
    state_hash: String,
    binding: [u8; 32],
}

impl Deployment {
    fn new() -> Self {
        let mut fixture = StartupDirectory::new();
        let mut payload: serde_json::Value = serde_json::from_str(&bootstrap_payload()).unwrap();
        payload["authorizationState"] = serde_json::json!("1d".repeat(16));
        payload["authorization"].as_array_mut().unwrap().truncate(1);
        let original = sign_policy(&fixture, &payload.to_string());
        fixture.write("credentials.json", &original.envelope, 0o600);
        fixture.write_checkpoint(&original.hash);
        fixture.2 = original.hash.clone();
        let trust = BootstrapTrust::from_hex(fixture.trusted_key(), &original.hash).unwrap();
        let config = BootstrapConfiguration::from_json(
            std::str::from_utf8(&original.envelope).unwrap(),
            &trust,
        )
        .unwrap();
        let binding = config.authorization_state_binding().unwrap();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(fixture.0.join("state"))
            .unwrap();
        let state = fixture.0.join("state/current");
        let key = AuthorizationKey::new(Zeroizing::new(KEY));
        let hash = AuthorizationStateStore::initialize(&state, &key, &binding).unwrap();
        let mut store = AuthorizationStateStore::load(&state, &hash, &key, &binding).unwrap();
        let unlocked = store.prepare(false, &key).unwrap();
        store.commit(&unlocked, &key).unwrap();
        let app = ekdys_package::Package::read(&fixture.0.join("application")).unwrap();
        let saved = store
            .prepare_permission(
                PermissionKey::for_package(&app, ekdys_core::Capability::AppHandle).unwrap(),
                true,
                &key,
            )
            .unwrap();
        store.commit(&saved, &key).unwrap();
        let state_hash = store.expected_hash();
        Self {
            fixture,
            original,
            payload,
            state,
            state_hash,
            binding,
        }
    }

    fn candidate(&self) -> Policy {
        let mut candidate = self.payload.clone();
        candidate["authorization"] = reference_authorization();
        sign_policy(&self.fixture, &candidate.to_string())
    }

    fn command(&self, mode: &str, candidate: &Policy, app: &Path, ext: Option<&Path>) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command
            .args([mode])
            .arg(self.fixture.0.join("credentials.json"))
            .arg(self.fixture.checkpoint_path())
            .arg(self.fixture.trusted_key())
            .arg(&self.original.hash)
            .arg(&candidate.hash)
            .arg("--authorization-state")
            .arg(&self.state)
            .arg(&self.state_hash)
            .arg(app)
            .args(ext)
            .env("EKDYS_SERVER_PORT", "invalid-port")
            .stdin(Stdio::piped());
        command
    }

    fn run(
        &self,
        mode: &str,
        candidate: &Policy,
        app: &Path,
        ext: Option<&Path>,
        key: &[u8; 32],
        output: OutputMode,
    ) -> (Output, bool) {
        let mut owner = ChildOwner::spawn(
            self.command(mode, candidate, app, ext),
            output,
            OutputMode::Capture,
        )
        .unwrap();
        let mut input = owner.take_stdin().unwrap();
        let mut frame = Zeroizing::new(key.to_vec());
        frame.extend_from_slice(&candidate.envelope);
        if let Err(error) = input.write_all(&frame) {
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
        drop(input);
        let result = owner.finish(Duration::from_secs(5)).unwrap();
        assert!(!self.fixture.0.join("worker-started").exists());
        result
    }

    fn snapshots(&self) -> [FileState; 3] {
        [
            &self.fixture.0.join("credentials.json"),
            &self.fixture.checkpoint_path(),
            &self.state,
        ]
        .map(|path| file_state(path))
    }

    fn stage(&self, candidate: &Policy, installed: bool) {
        self.fixture.write(
            "checkpoint/current.json",
            serde_json::json!({
                "phase":"packages_pending", "root":self.fixture.trusted_key(),
                "oldHash":self.original.hash, "newHash":candidate.hash,
            })
            .to_string()
            .as_bytes(),
            0o600,
        );
        if installed {
            self.fixture
                .write("credentials.json", &candidate.envelope, 0o600);
        }
    }
}

type FileState = (Vec<u8>, u64, i64, i64, u32, u64);

#[test]
fn cold_package_publication_refuses_bad_candidates_and_busy_state_then_requires_fresh_runtime_consent()
 {
    let mut deployment = Deployment::new();
    let app = deployment.fixture.0.join("application");
    let ext = deployment.fixture.0.join("extension");
    let candidate = deployment.candidate();
    let original = deployment.snapshots();
    let key = AuthorizationKey::new(Zeroizing::new(KEY));
    let live = AuthorizationStateStore::load(
        &deployment.state,
        &deployment.state_hash,
        &key,
        &deployment.binding,
    )
    .unwrap();
    assert_publication(
        &deployment.run(
            "--publish-packages",
            &candidate,
            &app,
            Some(&ext),
            &KEY,
            OutputMode::Capture,
        ),
        1,
        b"",
        b"authorization_state_busy\n",
    );
    assert_eq!(deployment.snapshots(), original);
    drop(live);
    assert_publication(
        &deployment.run(
            "--publish-packages",
            &candidate,
            &app,
            Some(&ext),
            &[103; 32],
            OutputMode::Capture,
        ),
        1,
        b"",
        b"authorization_state_integrity\n",
    );
    assert_eq!(deployment.snapshots(), original);
    for (field, value, error) in [
        (
            "authorizationState",
            serde_json::Value::Null,
            "authorization_state_changed\n",
        ),
        (
            "administrator",
            serde_json::json!({"id":"administrator:other","publicKey":administrator()["publicKey"]}),
            "credential_administrator_changed\n",
        ),
    ] {
        let mut changed: serde_json::Value =
            serde_json::from_str(std::str::from_utf8(&candidate.envelope).unwrap()).unwrap();
        let mut payload: serde_json::Value =
            serde_json::from_str(changed["payload"].as_str().unwrap()).unwrap();
        payload[field] = value;
        changed = payload;
        let invalid = sign_policy(&deployment.fixture, &changed.to_string());
        assert_publication(
            &deployment.run(
                "--publish-packages",
                &invalid,
                &app,
                Some(&ext),
                &KEY,
                OutputMode::Capture,
            ),
            1,
            b"",
            error.as_bytes(),
        );
        assert_eq!(deployment.snapshots(), original);
    }
    // An extra allowance is not silently enrolled for an unselected extension.
    assert_publication(
        &deployment.run(
            "--publish-packages",
            &candidate,
            &app,
            None,
            &KEY,
            OutputMode::Capture,
        ),
        1,
        b"",
        b"authorization_package_selection_mismatch\n",
    );
    assert_eq!(deployment.snapshots(), original);
    assert_publication(
        &deployment.run(
            "--publish-packages",
            &candidate,
            &app,
            Some(&ext),
            &KEY,
            OutputMode::Capture,
        ),
        0,
        format!("packages_published {}\n", candidate.hash).as_bytes(),
        b"",
    );
    assert_eq!(file_state(&deployment.state), original[2]);
    deployment.fixture.2 = candidate.hash.clone();

    // A saved Allow survives as history, while the new Host has no grant.
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--serve")
        .arg("--authorization-state")
        .arg(&deployment.state)
        .arg(&deployment.state_hash)
        .arg(deployment.fixture.0.join("certificate.pem"))
        .arg(deployment.fixture.0.join("private-key.pem"))
        .arg(deployment.fixture.0.join("credentials.json"))
        .arg(deployment.fixture.checkpoint_path())
        .arg(deployment.fixture.trusted_key())
        .arg(&candidate.hash)
        .arg(deployment.fixture.0.join("worker"))
        .arg(&app)
        .arg(&ext)
        .env("EKDYS_SERVER_PORT", "0")
        .stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let mut input = owner.take_stdin().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut offset = 0;
    assert_eq!(
        owner
            .stdout_line_after(&mut offset, deadline)
            .unwrap()
            .unwrap(),
        b"authorization_key_required\n",
    );
    input.write_all(&KEY).unwrap();
    let challenge = owner
        .stdout_line_after(&mut offset, deadline)
        .unwrap()
        .unwrap();
    let request = fixture_challenge(&deployment.fixture, &challenge).unwrap();
    let proof =
        ekdys_server::authorization::control::sign_control(&ADMINISTRATOR_SEED, &request).unwrap();
    input
        .write_all(format!("authenticate {}\n", proof.signature).as_bytes())
        .unwrap();
    let mut line = || {
        String::from_utf8(
            owner
                .stdout_line_after(&mut offset, deadline)
                .unwrap()
                .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(line(), "control_authenticated\n");
    assert!(line().starts_with("ready localhost:"));
    input.write_all(b"start app\n").unwrap();
    assert_eq!(line(), "control_rejected permission_denied\n");
    assert!(!deployment.fixture.0.join("worker-started").exists());
    input.write_all(b"approve app\nyes\n").unwrap();
    assert!(line().starts_with("consent dev.ekdys.chat host.app.handle "));
    let prepared = line();
    let fields: Vec<_> = prepared.split_whitespace().collect();
    assert_eq!(fields[0], "authorization_state_prepared");
    assert_eq!(fields.len(), 5);
    input
        .write_all(format!("commit authorization {}\n", fields[2]).as_bytes())
        .unwrap();
    assert_eq!(line(), "control_ok\n");
    input.write_all(b"start app\nquit\n").unwrap();
    drop(input);
    let (output, timed_out) = owner.finish_at(deadline).unwrap();
    assert!(!timed_out);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty());
    assert!(
        deployment.fixture.0.join("worker-started").exists(),
        "{output:?}"
    );
    assert!(
        startup_messages(&output.stdout)
            .iter()
            .any(|line| line == "control_rejected worker_exited")
    );
}

#[test]
fn package_pending_old_new_and_lost_success_recover_forward_and_recheck_actual_packages() {
    for installed in [false, true] {
        let deployment = Deployment::new();
        let candidate = deployment.candidate();
        let app = deployment.fixture.0.join("application");
        let ext = deployment.fixture.0.join("extension");
        let state_before = file_state(&deployment.state);
        deployment.stage(&candidate, installed);
        let before = deployment.snapshots();
        check_current(
            &deployment.fixture,
            &deployment.original.hash,
            b"credential_checkpoint_pending\n",
        );
        check_current(
            &deployment.fixture,
            &candidate.hash,
            b"credential_checkpoint_pending\n",
        );
        // The restriction recovery command must not finish a package transaction.
        let mut command = publication_command(
            &deployment.fixture,
            &deployment.fixture.0.join("credentials.json"),
            &deployment.original.hash,
            &candidate.hash,
        );
        let mut args: Vec<_> = command.get_args().map(OsString::from).collect();
        args[0] = "--recover-credentials".into();
        command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command.args(args).stdin(Stdio::piped());
        let mut owner =
            ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
        let mut input = owner.take_stdin().unwrap();
        input.write_all(&candidate.envelope).unwrap();
        drop(input);
        assert_publication(
            &owner.finish(Duration::from_secs(5)).unwrap(),
            1,
            b"",
            b"credential_checkpoint_mismatch\n",
        );
        assert_eq!(deployment.snapshots(), before);
        assert_publication(
            &deployment.run(
                "--recover-packages",
                &candidate,
                &app,
                None,
                &KEY,
                OutputMode::Capture,
            ),
            1,
            b"",
            b"authorization_package_selection_mismatch\n",
        );
        assert_eq!(deployment.snapshots(), before);
        assert_publication(
            &deployment.run(
                "--recover-packages",
                &candidate,
                &app,
                Some(&ext),
                &KEY,
                OutputMode::Capture,
            ),
            0,
            format!("packages_recovered {}\n", candidate.hash).as_bytes(),
            b"",
        );
        let ready = deployment.snapshots();
        assert_eq!(ready[2], state_before);
        assert_publication(
            &deployment.run(
                "--recover-packages",
                &candidate,
                &app,
                None,
                &KEY,
                OutputMode::Capture,
            ),
            1,
            b"",
            b"authorization_package_selection_mismatch\n",
        );
        assert_eq!(deployment.snapshots(), ready);
        assert_publication(
            &deployment.run(
                "--recover-packages",
                &candidate,
                &app,
                Some(&ext),
                &KEY,
                OutputMode::Disconnected,
            ),
            1,
            b"",
            b"credential_publication_unknown\n",
        );
        assert_eq!(deployment.snapshots(), ready);
        assert_publication(
            &deployment.run(
                "--recover-packages",
                &candidate,
                &app,
                Some(&ext),
                &KEY,
                OutputMode::Capture,
            ),
            0,
            format!("packages_recovered {}\n", candidate.hash).as_bytes(),
            b"",
        );
        assert_eq!(deployment.snapshots(), ready);
    }
}

fn confidential_payload(
    deployment: &Deployment,
    public: &serde_json::Value,
    revision: u64,
) -> serde_json::Value {
    let raw = public.to_string();
    let (envelope, root) = signed_configuration(&raw);
    let trust = BootstrapTrust::from_hex(&root, &configuration_hash(&raw)).unwrap();
    let configuration = BootstrapConfiguration::from_json(&envelope, &trust).unwrap();
    let key = AuthorizationKey::new(Zeroizing::new(KEY));
    assert_eq!(root, deployment.fixture.trusted_key());
    let mut payload = public.clone();
    payload["authorization"] = serde_json::json!({
        "sealed":configuration.seal_authorization(&key, revision).unwrap(),
    });
    payload
}

#[test]
fn package_expansion_preserves_confidentiality_revision_and_credential_revocation() {
    let mut deployment = Deployment::new();
    let app = deployment.fixture.0.join("application");
    let ext = deployment.fixture.0.join("extension");
    let mut revoked = deployment.payload.clone();
    revoked["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let confidential = sign_policy(
        &deployment.fixture,
        &confidential_payload(&deployment, &revoked, 1).to_string(),
    );
    let state_before = file_state(&deployment.state);
    assert_publication(
        &deployment.run(
            "--publish-packages",
            &confidential,
            &app,
            None,
            &KEY,
            OutputMode::Capture,
        ),
        0,
        format!("packages_published {}\n", confidential.hash).as_bytes(),
        b"",
    );
    deployment.original = confidential;
    let before = deployment.snapshots();
    let mut expanded = revoked.clone();
    expanded["authorization"] = reference_authorization();
    let mut resurrected = expanded.clone();
    resurrected["subjects"][0] = deployment.payload["subjects"][0].clone();
    for (payload, diagnostic) in [
        (expanded.clone(), "authorization_confidentiality_required\n"),
        (
            confidential_payload(&deployment, &expanded, 1),
            "authorization_revision_invalid\n",
        ),
        (
            confidential_payload(&deployment, &resurrected, 2),
            "credential_update_not_restrictive\n",
        ),
    ] {
        let candidate = sign_policy(&deployment.fixture, &payload.to_string());
        assert_publication(
            &deployment.run(
                "--publish-packages",
                &candidate,
                &app,
                Some(&ext),
                &KEY,
                OutputMode::Capture,
            ),
            1,
            b"",
            diagnostic.as_bytes(),
        );
        assert_eq!(deployment.snapshots(), before);
    }
    let candidate = sign_policy(
        &deployment.fixture,
        &confidential_payload(&deployment, &expanded, 2).to_string(),
    );
    assert_publication(
        &deployment.run(
            "--publish-packages",
            &candidate,
            &app,
            Some(&ext),
            &KEY,
            OutputMode::Capture,
        ),
        0,
        format!("packages_published {}\n", candidate.hash).as_bytes(),
        b"",
    );
    assert_eq!(file_state(&deployment.state), state_before);
}

#[cfg(feature = "sqlcipher")]
#[test]
fn admitted_new_artifact_and_storage_ceiling_need_each_fresh_decision_and_real_worker_start() {
    let mut deployment = Deployment::new();
    let manifest = include_str!("../../../../../tests/fixtures/plugins/storage-js/plugin.json");
    let source = include_str!("../../../../../tests/fixtures/plugins/storage-js/plugin.js");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(deployment.fixture.0.join("replacement"))
        .unwrap();
    deployment
        .fixture
        .write("replacement/plugin.json", manifest.as_bytes(), 0o600);
    deployment
        .fixture
        .write("replacement/plugin.js", source.as_bytes(), 0o600);
    let app = deployment.fixture.0.join("replacement");
    let mut payload = deployment.payload.clone();
    payload["authorization"] = serde_json::json!([{
        "id":"dev.ekdys.storage-reference",
        "packageHash":ekdys_package::package_sha256(manifest, source).unwrap(),
        "capabilities":["host.app.handle", "host.storage.read", "host.storage.write"],
    }]);
    let candidate = sign_policy(&deployment.fixture, &payload.to_string());
    let state_before = file_state(&deployment.state);
    assert_publication(
        &deployment.run(
            "--publish-packages",
            &candidate,
            &app,
            None,
            &KEY,
            OutputMode::Capture,
        ),
        0,
        format!("packages_published {}\n", candidate.hash).as_bytes(),
        b"",
    );
    assert_eq!(file_state(&deployment.state), state_before);
    deployment.fixture.2 = candidate.hash.clone();
    let worker =
        std::env::var_os("EKDYS_STORAGE_TEST_WORKER").expect("explicit real worker required");
    assert!(Path::new(&worker).is_file());
    // The second process observes saved new-package Allow decisions, but still
    // cannot start. No Store is opened: this verifies publication and consent,
    // while the original native plan verifies the separate data lifecycle.
    for first_start in [true, false] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command
            .arg("--serve")
            .arg("--authorization-state")
            .arg(&deployment.state)
            .arg(&deployment.state_hash)
            .arg(deployment.fixture.0.join("certificate.pem"))
            .arg(deployment.fixture.0.join("private-key.pem"))
            .arg(deployment.fixture.0.join("credentials.json"))
            .arg(deployment.fixture.checkpoint_path())
            .arg(deployment.fixture.trusted_key())
            .arg(&candidate.hash)
            .arg(&worker)
            .arg(&app)
            .env("EKDYS_SERVER_PORT", "0")
            .stdin(Stdio::piped());
        let mut owner =
            ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
        let mut input = owner.take_stdin().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut offset = 0;
        let read = |owner: &mut ChildOwner, offset: &mut usize| {
            String::from_utf8(owner.stdout_line_after(offset, deadline).unwrap().unwrap()).unwrap()
        };
        assert_eq!(
            read(&mut owner, &mut offset),
            "authorization_key_required\n"
        );
        input.write_all(&KEY).unwrap();
        let challenge = read(&mut owner, &mut offset);
        let request = fixture_challenge(&deployment.fixture, challenge.as_bytes()).unwrap();
        let proof =
            ekdys_server::authorization::control::sign_control(&ADMINISTRATOR_SEED, &request)
                .unwrap();
        input
            .write_all(format!("authenticate {}\n", proof.signature).as_bytes())
            .unwrap();
        assert_eq!(read(&mut owner, &mut offset), "control_authenticated\n");
        assert!(read(&mut owner, &mut offset).starts_with("ready localhost:"));
        input.write_all(b"start app\n").unwrap();
        assert_eq!(
            read(&mut owner, &mut offset),
            "control_rejected permission_denied\n"
        );
        if first_start {
            for (command, capability) in [
                ("approve app", "host.app.handle"),
                ("approve storage read", "host.storage.read"),
                ("approve storage write", "host.storage.write"),
            ] {
                input
                    .write_all(format!("{command}\nyes\n").as_bytes())
                    .unwrap();
                assert!(read(&mut owner, &mut offset).starts_with(&format!(
                    "consent dev.ekdys.storage-reference {capability} "
                )));
                let prepared = read(&mut owner, &mut offset);
                let fields: Vec<_> = prepared.split_whitespace().collect();
                assert_eq!(fields[0], "authorization_state_prepared");
                assert_eq!(fields.len(), 5);
                assert_eq!(fields[1], deployment.state_hash);
                input
                    .write_all(format!("commit authorization {}\n", fields[2]).as_bytes())
                    .unwrap();
                deployment.state_hash = fields[2].to_owned();
                assert_eq!(read(&mut owner, &mut offset), "control_ok\n");
            }
            input.write_all(b"start app\nstatus\n").unwrap();
            assert_eq!(read(&mut owner, &mut offset), "control_ok\n");
            let status: serde_json::Value =
                serde_json::from_str(&read(&mut owner, &mut offset)).unwrap();
            assert_eq!(status["application"]["id"], "dev.ekdys.storage-reference");
            assert!(status["application"]["call_error"].is_null());
        }
        input.write_all(b"quit\n").unwrap();
        drop(input);
        let (output, timed_out) = owner.finish_at(deadline).unwrap();
        assert!(!timed_out);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty());
    }
}

#[path = "packages/management.rs"]
mod management;
