use super::*;
use std::os::unix::fs::MetadataExt;

#[path = "startup_credentials/state_recovery.rs"]
mod state_recovery;

#[path = "storage_publication.rs"]
mod storage_publication;

const WRAPPING_KEY: [u8; 32] = [75; 32];
const REPLACEMENT_KEY: [u8; 32] = [79; 32];
const DATA_KEY: [u8; 32] = [83; 32];
const RECOVERY_KEY: [u8; 32] = [89; 32];
const STATE_ID: [u8; 16] = [29; 16];
const DEPLOYMENT: [u8; 16] = [31; 16];
const KEY_PROMPT: &[u8] = b"startup_provider_required\n";

/// Synthetic external provider bytes, assembled independently of the product
/// decoder. The fixture supplies public selection and purpose explicitly.
pub(super) fn provider_response(
    purpose: u8,
    status: u8,
    deployment: &[u8; 16],
    hash: &str,
    key: &[u8; 32],
) -> zeroize::Zeroizing<[u8; 96]> {
    let mut response = zeroize::Zeroizing::new([0; 96]);
    response[..8].copy_from_slice(b"EKDYSKEY");
    response[8] = purpose;
    response[9] = status;
    response[16..32].copy_from_slice(deployment);
    if status == 1 {
        response[32..64].copy_from_slice(&fixture_hex(hash).unwrap());
        response[64..].copy_from_slice(key);
    }
    response
}

fn fixture_hex(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digit = |byte: u8| match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                _ => None,
            };
            Some(digit(pair[0])? * 16 + digit(pair[1])?)
        })
        .collect()
}

/// Existing lifecycle fixtures describe their source key followed by operation
/// input. Replace only that first source slot with the provider's strict frame;
/// truncation and trailing data remain real bytes passed to the actual CLI.
pub(super) fn provider_input(arguments: &[OsString], input: &[u8]) -> zeroize::Zeroizing<Vec<u8>> {
    let mode = arguments.first().and_then(|value| value.to_str());
    let selection = if let Some(index) = arguments
        .iter()
        .position(|value| value == "--startup-credentials")
    {
        Some((
            if mode == Some("--recover-authorization-state") {
                3
            } else {
                1
            },
            index + 2,
            index + 3,
        ))
    } else {
        match mode {
            Some(
                "--update-startup-expectations"
                | "--update-startup-storage"
                | "--rewrap-startup-credentials"
                | "--prepare-startup-recovery",
            ) => Some((4, 2, 3)),
            Some("--recover-startup-credentials" | "--rewrap-startup-recovery") => Some((5, 2, 3)),
            Some("--publish-startup-storage") => Some((4, 4, 5)),
            _ => None,
        }
    };
    let Some((purpose, hash_index, deployment_index)) = selection else {
        return zeroize::Zeroizing::new(input.to_vec());
    };
    let parsed = || {
        let hash = fixture_hex(arguments.get(hash_index)?.to_str()?)?;
        let deployment = fixture_hex(arguments.get(deployment_index)?.to_str()?)?;
        (hash.len() == 32 && deployment.len() == 16).then_some((hash, deployment))
    };
    let Some((hash, deployment)) = parsed() else {
        // Invalid public arguments must fail before requesting any source bytes.
        return zeroize::Zeroizing::new(input.to_vec());
    };
    let mut response = zeroize::Zeroizing::new(Vec::with_capacity(64 + input.len()));
    response.extend_from_slice(b"EKDYSKEY");
    response.extend_from_slice(&[purpose, 1, 0, 0, 0, 0, 0, 0]);
    response.extend_from_slice(&deployment);
    response.extend_from_slice(&hash);
    response.extend_from_slice(input);
    response
}

struct StartupCredentialsFixture {
    startup: StartupDirectory,
    state: PathBuf,
    credentials: PathBuf,
    state_hash: String,
}

impl StartupCredentialsFixture {
    fn new() -> Self {
        let mut startup = StartupDirectory::new();
        let mut payload: serde_json::Value = serde_json::from_str(&bootstrap_payload()).unwrap();
        payload["authorizationState"] = hex(&STATE_ID).into();
        let payload = payload.to_string();
        let (configuration, root) = signed_configuration(&payload);
        startup.1 = root;
        startup.2 = configuration_hash(&payload);
        startup.write("credentials.json", configuration.as_bytes(), 0o600);
        startup.write_checkpoint(startup.configuration_hash());
        for name in ["authorization", "custody"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(startup.0.join(name))
                .unwrap();
        }
        let trust = ekdys_server::bootstrap::credentials::BootstrapTrust::from_hex(
            startup.trusted_key(),
            startup.configuration_hash(),
        )
        .unwrap();
        let configuration =
            ekdys_server::bootstrap::credentials::BootstrapConfiguration::from_json(
                &configuration,
                &trust,
            )
            .unwrap();
        let key = ekdys_server::authorization::sealed::AuthorizationKey::new(
            zeroize::Zeroizing::new(DATA_KEY),
        );
        let state = startup.0.join("authorization/current.enc");
        let state_hash = ekdys_server::authorization::state::AuthorizationStateStore::initialize(
            &state,
            &key,
            &configuration.authorization_state_binding().unwrap(),
        )
        .unwrap();
        let credentials = startup.0.join("custody/startup.enc");
        Self {
            startup,
            state,
            credentials,
            state_hash,
        }
    }

    fn seal_arguments(&self) -> Vec<OsString> {
        vec![
            "--seal-startup-credentials".into(),
            self.credentials.clone().into_os_string(),
            hex(&DEPLOYMENT).into(),
            self.startup.trusted_key().into(),
            self.startup.configuration_hash().into(),
            hex(&STATE_ID).into(),
            self.state_hash.clone().into(),
        ]
    }

    fn startup_arguments(&self, credentials_hash: &str, serve: bool) -> Vec<OsString> {
        let mut arguments = vec![
            if serve { "--serve" } else { "--check-config" }.into(),
            "--startup-credentials".into(),
            self.credentials.clone().into_os_string(),
            credentials_hash.into(),
            hex(&DEPLOYMENT).into(),
            self.state.clone().into_os_string(),
            self.startup.0.join("certificate.pem").into_os_string(),
            self.startup.0.join("private-key.pem").into_os_string(),
            self.startup.0.join("credentials.json").into_os_string(),
            self.startup.checkpoint_path().into_os_string(),
        ];
        if serve {
            arguments.extend([
                self.startup.0.join("worker").into_os_string(),
                self.startup.0.join("application").into_os_string(),
                self.startup.0.join("extension").into_os_string(),
            ]);
        }
        arguments
    }

    fn transfer_arguments(
        &self,
        mode: &str,
        source: &Path,
        source_hash: &str,
        destination: &Path,
    ) -> Vec<OsString> {
        vec![
            mode.into(),
            source.as_os_str().to_owned(),
            source_hash.into(),
            hex(&DEPLOYMENT).into(),
            destination.as_os_str().to_owned(),
        ]
    }

    fn update_arguments(
        &self,
        source_hash: &str,
        destination: &Path,
        state_hash: &str,
    ) -> Vec<OsString> {
        vec![
            "--update-startup-expectations".into(),
            self.credentials.clone().into_os_string(),
            source_hash.into(),
            hex(&DEPLOYMENT).into(),
            destination.as_os_str().to_owned(),
            self.startup.configuration_hash().into(),
            state_hash.into(),
        ]
    }

    fn recover_state_arguments(&self, snapshot: &Path, snapshot_hash: &str) -> Vec<OsString> {
        vec![
            "--recover-authorization-state".into(),
            "--startup-credentials".into(),
            snapshot.as_os_str().to_owned(),
            snapshot_hash.into(),
            hex(&DEPLOYMENT).into(),
            self.state.clone().into_os_string(),
            self.startup.0.join("credentials.json").into_os_string(),
            self.startup.checkpoint_path().into_os_string(),
            self.state_hash.clone().into(),
        ]
    }

    fn prepare_state(&self) -> ekdys_server::authorization::state::StateCandidate {
        use ekdys_server::{
            authorization::sealed::AuthorizationKey,
            authorization::state::AuthorizationStateStore,
            bootstrap::credentials::{BootstrapConfiguration, BootstrapTrust},
        };

        let trust = BootstrapTrust::from_hex(
            self.startup.trusted_key(),
            self.startup.configuration_hash(),
        )
        .unwrap();
        let configuration = BootstrapConfiguration::from_json(
            &fs::read_to_string(self.startup.0.join("credentials.json")).unwrap(),
            &trust,
        )
        .unwrap();
        let binding = configuration.authorization_state_binding().unwrap();
        let key = AuthorizationKey::new(zeroize::Zeroizing::new(DATA_KEY));
        let owner =
            AuthorizationStateStore::load(&self.state, &self.state_hash, &key, &binding).unwrap();
        owner.prepare(false, &key).unwrap()
    }

    fn recovery_input(ciphertext: &str) -> zeroize::Zeroizing<Vec<u8>> {
        let mut input = zeroize::Zeroizing::new(Vec::with_capacity(32 + ciphertext.len()));
        input.extend_from_slice(&WRAPPING_KEY);
        input.extend_from_slice(ciphertext.as_bytes());
        input
    }

    fn rewrap_input(replacement: &[u8; 32]) -> zeroize::Zeroizing<[u8; 64]> {
        let mut bytes = zeroize::Zeroizing::new([0; 64]);
        bytes[..32].copy_from_slice(&WRAPPING_KEY);
        bytes[32..].copy_from_slice(replacement);
        bytes
    }

    fn run(
        &self,
        arguments: &[OsString],
        input: Option<&[u8]>,
        close_input: bool,
        stdout: OutputMode,
    ) -> (Output, bool) {
        let prepared = input.map(|input| provider_input(arguments, input));
        self.run_raw(
            arguments,
            prepared.as_deref().map(Vec::as_slice),
            close_input,
            stdout,
        )
    }

    fn run_raw(
        &self,
        arguments: &[OsString],
        input: Option<&[u8]>,
        close_input: bool,
        stdout: OutputMode,
    ) -> (Output, bool) {
        self.run_frame(
            arguments,
            input,
            close_input,
            stdout,
            provider_fixture::sign,
        )
        .0
    }

    fn run_frame(
        &self,
        arguments: &[OsString],
        input: Option<&[u8]>,
        close_input: bool,
        stdout: OutputMode,
        supply: impl FnOnce(&[u8], &[u8]) -> zeroize::Zeroizing<Vec<u8>>,
    ) -> ((Output, bool), Option<zeroize::Zeroizing<Vec<u8>>>) {
        self.startup.reset_worker_markers();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command.args(arguments).env_remove("EKDYS_SERVER_PORT");
        let mut command = provider_fixture::command(command);
        command.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let protected = provider_fixture::protected(arguments);
        let mut owner = ChildOwner::spawn(
            command,
            if protected {
                OutputMode::Capture
            } else {
                stdout
            },
            OutputMode::Capture,
        )
        .expect("startup credentials child must launch");
        let mut held = owner.take_stdin();
        let deadline = Instant::now() + Duration::from_secs(5);
        let challenge = protected
            .then(|| provider_fixture::challenge(&mut owner, &mut 0, deadline))
            .flatten();
        let response = challenge
            .as_deref()
            .and_then(|challenge| input.map(|bytes| supply(bytes, challenge)));
        if protected && matches!(stdout, OutputMode::Disconnected) {
            owner.disconnect_stdout();
        }
        let supplied = if protected {
            response.as_deref().map(Vec::as_slice)
        } else {
            input
        };
        if let Some(bytes) = supplied {
            let written = held.as_mut().unwrap().write_all(bytes);
            if let Err(error) = written {
                assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            }
        }
        if close_input {
            drop(held.take());
        }
        let completed = owner.finish_at(deadline);
        drop(held);
        let mut result = completed.expect("startup credentials capture and child cleanup");
        provider_fixture::remove_challenge(&mut result.0, challenge.as_deref());
        assert!(
            !result.1,
            "startup credentials command exceeded its original deadline"
        );
        assert!(!self.startup.0.join("worker-started").try_exists().unwrap());
        (result, response)
    }

    fn seal_input() -> zeroize::Zeroizing<[u8; 64]> {
        let mut bytes = zeroize::Zeroizing::new([0; 64]);
        bytes[..32].copy_from_slice(&WRAPPING_KEY);
        bytes[32..].copy_from_slice(&DATA_KEY);
        bytes
    }

    fn seal(&self) -> String {
        let output = self.run(
            &self.seal_arguments(),
            Some(Self::seal_input().as_ref()),
            true,
            OutputMode::Capture,
        );
        assert_eq!(output.0.status.code(), Some(0));
        assert!(output.0.stderr.is_empty());
        let stored = fs::read(&self.credentials).unwrap();
        assert_eq!(stored.len(), 608);
        assert!(
            stored
                .iter()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
        );
        assert_eq!(
            fs::metadata(&self.credentials).unwrap().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::metadata(&self.credentials).unwrap().nlink(), 1);
        let hash = hex(ring::digest::digest(&ring::digest::SHA256, &stored).as_ref());
        assert_eq!(
            output.0.stdout,
            format!("startup_credentials_sealed {hash}\n").as_bytes()
        );
        hash
    }

    fn check(&self, credentials_hash: &str) {
        let result = self.run(
            &self.startup_arguments(credentials_hash, false),
            Some(&WRAPPING_KEY),
            true,
            OutputMode::Capture,
        );
        assert_result(&result, 0, b"startup_provider_required\nconfig_ok\n", b"");
    }
}

fn file_identity(path: &Path) -> (Vec<u8>, u64, i64, i64, u32, u64) {
    let metadata = fs::symlink_metadata(path).unwrap();
    (
        fs::read(path).unwrap(),
        metadata.ino(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.mode(),
        metadata.nlink(),
    )
}

fn assert_result(result: &(Output, bool), code: i32, stdout: &[u8], stderr: &[u8]) {
    assert!(!result.1);
    assert_eq!(result.0.status.code(), Some(code));
    assert_eq!(result.0.stdout, stdout);
    assert_eq!(result.0.stderr, stderr);
}

#[test]
fn startup_provider_refusals_preserve_all_selected_files_and_ready_supply_can_recover() {
    let fixture = StartupCredentialsFixture::new();
    let hash = fixture.seal();
    fixture.check(&hash);
    let arguments = fixture.startup_arguments(&hash, false);
    let paths = [
        fixture.credentials.clone(),
        fixture.state.clone(),
        fixture.startup.0.join("credentials.json"),
        fixture.startup.checkpoint_path(),
    ];
    let identities = paths.each_ref().map(|path| file_identity(path));
    let ready = provider_response(1, 1, &DEPLOYMENT, &hash, &WRAPPING_KEY);
    let old_pin = if hash.starts_with('a') {
        "b".repeat(64)
    } else {
        "a".repeat(64)
    };
    for (purpose, status, deployment, pin, expected) in [
        (1, 2, DEPLOYMENT, hash.as_str(), "startup_provider_locked"),
        (1, 3, DEPLOYMENT, hash.as_str(), "startup_provider_missing"),
        (
            1,
            4,
            DEPLOYMENT,
            hash.as_str(),
            "startup_provider_unavailable",
        ),
        (2, 1, DEPLOYMENT, hash.as_str(), "startup_provider_purpose"),
        (5, 1, DEPLOYMENT, hash.as_str(), "startup_provider_purpose"),
        (1, 1, [32; 16], hash.as_str(), "startup_provider_deployment"),
        (
            1,
            1,
            DEPLOYMENT,
            old_pin.as_str(),
            "startup_provider_mismatch",
        ),
    ] {
        let response = provider_response(purpose, status, &deployment, pin, &WRAPPING_KEY);
        let refused = fixture.run_raw(
            &arguments,
            Some(response.as_ref()),
            true,
            OutputMode::Capture,
        );
        assert_result(&refused, 1, KEY_PROMPT, format!("{expected}\n").as_bytes());
        assert_eq!(paths.each_ref().map(|path| file_identity(path)), identities);
        let recovered =
            fixture.run_raw(&arguments, Some(ready.as_ref()), true, OutputMode::Capture);
        assert_result(
            &recovered,
            0,
            b"startup_provider_required\nconfig_ok\n",
            b"",
        );
        assert_eq!(paths.each_ref().map(|path| file_identity(path)), identities);
    }
    // A former raw source key is deliberately sent without the fixture's frame
    // adapter. EOF must reject it rather than selecting an implicit source.
    let refused = fixture.run_raw(&arguments, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_result(
        &refused,
        1,
        KEY_PROMPT,
        b"invalid_startup_provider_response\n",
    );
    assert_eq!(paths.each_ref().map(|path| file_identity(path)), identities);
    fixture.check(&hash);
}

#[test]
fn startup_provider_replay_wrong_signer_and_changed_frames_preserve_files_until_fresh_supply() {
    let fixture = StartupCredentialsFixture::new();
    let hash = fixture.seal();
    let arguments = fixture.startup_arguments(&hash, false);
    let paths = [
        fixture.credentials.clone(),
        fixture.state.clone(),
        fixture.startup.0.join("credentials.json"),
        fixture.startup.checkpoint_path(),
    ];
    let retained = paths.each_ref().map(|path| file_identity(path));
    let template = provider_response(1, 1, &DEPLOYMENT, &hash, &WRAPPING_KEY);
    let (accepted, first_response) = fixture.run_frame(
        &arguments,
        Some(template.as_ref()),
        true,
        OutputMode::Capture,
        provider_fixture::sign,
    );
    assert_result(&accepted, 0, b"startup_provider_required\nconfig_ok\n", b"");
    let first_response = first_response.unwrap();
    // A completed process' signed response has identical public metadata and
    // root, but must never unlock a fresh process with a different challenge.
    let (replayed, _) = fixture.run_frame(
        &arguments,
        Some(&first_response),
        true,
        OutputMode::Capture,
        |response, _| zeroize::Zeroizing::new(response.to_vec()),
    );
    assert_result(&replayed, 1, KEY_PROMPT, b"startup_provider_challenge\n");
    assert_eq!(paths.each_ref().map(|path| file_identity(path)), retained);
    let (wrong_provider, _) = fixture.run_frame(
        &arguments,
        Some(template.as_ref()),
        true,
        OutputMode::Capture,
        |response, challenge| provider_fixture::sign_with_seed(response, challenge, &[0x43; 32]),
    );
    assert_result(
        &wrong_provider,
        1,
        KEY_PROMPT,
        b"startup_provider_signature\n",
    );
    assert_eq!(paths.each_ref().map(|path| file_identity(path)), retained);
    for offset in [9, 64, 128, 191] {
        let (changed, _) = fixture.run_frame(
            &arguments,
            Some(template.as_ref()),
            true,
            OutputMode::Capture,
            |response, challenge| {
                let mut signed = provider_fixture::sign(response, challenge);
                signed[offset] ^= if offset == 9 { 3 } else { 1 };
                signed
            },
        );
        assert_result(&changed, 1, KEY_PROMPT, b"startup_provider_signature\n");
        assert_eq!(paths.each_ref().map(|path| file_identity(path)), retained);
    }
    // Old unsigned frames and surplus bytes reach the actual strict EOF path.
    let (old_frame, _) = fixture.run_frame(
        &arguments,
        Some(template.as_ref()),
        true,
        OutputMode::Capture,
        |response, _| zeroize::Zeroizing::new(response.to_vec()),
    );
    assert_result(
        &old_frame,
        1,
        KEY_PROMPT,
        b"invalid_startup_provider_response\n",
    );
    let mut trailing = zeroize::Zeroizing::new(template.to_vec());
    trailing.push(0);
    let refused = fixture.run_raw(&arguments, Some(&trailing), true, OutputMode::Capture);
    assert_result(
        &refused,
        1,
        KEY_PROMPT,
        b"invalid_startup_provider_response\n",
    );
    assert_eq!(paths.each_ref().map(|path| file_identity(path)), retained);
    fixture.check(&hash);
    assert_eq!(paths.each_ref().map(|path| file_identity(path)), retained);
}

#[test]
fn startup_credentials_seals_exact_handoff_checks_without_rewriting_and_keeps_following_control_input()
 {
    let fixture = StartupCredentialsFixture::new();
    let protected = [
        fixture.startup.0.join("credentials.json"),
        fixture.startup.checkpoint_path(),
        fixture.state.clone(),
    ];
    let before = protected.each_ref().map(|path| file_identity(path));
    let hash = fixture.seal();
    let retained = file_identity(&fixture.credentials);
    fixture.check(&hash);
    assert_eq!(fixture.seal(), hash);
    assert_eq!(file_identity(&fixture.credentials), retained);
    assert_eq!(protected.each_ref().map(|path| file_identity(path)), before);

    // One real pipe write places control immediately after the exact key.
    // It must reach the existing proof parser, without any key-reader prefetch.
    let mut input = zeroize::Zeroizing::new(Vec::from(WRAPPING_KEY));
    input.extend_from_slice(b"authenticate invalid\n");
    let refused = fixture.run(
        &fixture.startup_arguments(&hash, true),
        Some(&input),
        true,
        OutputMode::Capture,
    );
    assert_eq!(refused.0.status.code(), Some(1));
    assert_eq!(refused.0.stderr, b"invalid_control_proof\n");
    let output = std::str::from_utf8(&refused.0.stdout).unwrap();
    let mut lines = output.lines();
    assert_eq!(lines.next(), Some("startup_provider_required"));
    let challenge = lines.next().unwrap();
    fixture_challenge(&fixture.startup, format!("{challenge}\n").as_bytes()).unwrap();
    assert_eq!(lines.next(), None);
    assert!(!output.contains("consent "));
    assert_eq!(file_identity(&fixture.credentials), retained);
    assert_eq!(protected.each_ref().map(|path| file_identity(path)), before);
    fixture.check(&hash);
}

#[test]
fn startup_credentials_refuses_wrong_credentials_sources_and_locations_then_corrected_handoff_recovers()
 {
    let fixture = StartupCredentialsFixture::new();
    let hash = fixture.seal();
    fixture.check(&hash);
    let retained = file_identity(&fixture.credentials);
    let normal = fixture.startup_arguments(&hash, false);
    for (arguments, key, error, prompt) in [
        (
            normal.clone(),
            WRAPPING_KEY.map(|byte| byte ^ 1),
            "startup_credentials_integrity",
            true,
        ),
        (
            {
                let mut arguments = normal.clone();
                arguments[3] = "a".repeat(64).into();
                arguments
            },
            WRAPPING_KEY,
            "startup_credentials_mismatch",
            true,
        ),
        (
            {
                let mut arguments = normal.clone();
                arguments[4] = hex(&[32; 16]).into();
                arguments
            },
            WRAPPING_KEY,
            "startup_credentials_integrity",
            true,
        ),
        (
            {
                let mut arguments = normal.clone();
                arguments[3] = "invalid".into();
                arguments
            },
            WRAPPING_KEY,
            "invalid_startup_credentials_hash",
            false,
        ),
        (
            {
                let mut arguments = normal.clone();
                arguments[4] = hex(&[0; 16]).into();
                arguments
            },
            WRAPPING_KEY,
            "invalid_startup_credentials_deployment",
            false,
        ),
        (
            {
                let mut arguments = normal.clone();
                arguments[2] = fixture.startup.0.join("credentials.json").into_os_string();
                arguments
            },
            WRAPPING_KEY,
            "startup_credentials_invalid_target",
            false,
        ),
        (
            {
                let mut arguments = normal.clone();
                arguments[2] = fixture.state.clone().into_os_string();
                arguments
            },
            WRAPPING_KEY,
            "startup_credentials_invalid_target",
            false,
        ),
        (
            {
                let mut arguments = normal.clone();
                arguments[2] = fixture.startup.checkpoint_path().into_os_string();
                arguments
            },
            WRAPPING_KEY,
            "startup_credentials_invalid_target",
            false,
        ),
    ] {
        let output = fixture.run(&arguments, Some(&key), true, OutputMode::Capture);
        assert_result(
            &output,
            1,
            if prompt { KEY_PROMPT } else { b"" },
            format!("{error}\n").as_bytes(),
        );
        assert_eq!(file_identity(&fixture.credentials), retained);
    }
    let saved = fs::read(&fixture.credentials).unwrap();
    fs::remove_file(&fixture.credentials).unwrap();
    let missing = fixture.run(&normal, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_result(
        &missing,
        1,
        KEY_PROMPT,
        b"startup_credentials_unavailable\n",
    );
    fixture.startup.write("custody/startup.enc", &saved, 0o644);
    let unsafe_file = fixture.run(&normal, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_result(
        &unsafe_file,
        1,
        KEY_PROMPT,
        b"startup_credentials_permissions\n",
    );
    fs::set_permissions(&fixture.credentials, fs::Permissions::from_mode(0o600)).unwrap();
    fixture.check(&hash);
    assert_eq!(fs::read(&fixture.credentials).unwrap(), saved);

    // Validly encrypted handoffs still cannot select another signed state ID
    // or silently adopt an unexpected current authorization snapshot.
    for (name, index, value, expected) in [
        (
            "other-id.enc",
            5,
            hex(&[30; 16]),
            "startup_credentials_state_mismatch",
        ),
        (
            "other-state.enc",
            6,
            "c".repeat(64),
            "authorization_state_mismatch",
        ),
    ] {
        let alternate = fixture.startup.0.join("custody").join(name);
        let mut plan = fixture.seal_arguments();
        plan[1] = alternate.clone().into_os_string();
        plan[index] = value.into();
        let created = fixture.run(
            &plan,
            Some(StartupCredentialsFixture::seal_input().as_ref()),
            true,
            OutputMode::Capture,
        );
        let bytes = fs::read(&alternate).unwrap();
        let alternate_hash = hex(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref());
        assert_result(
            &created,
            0,
            format!("startup_credentials_sealed {alternate_hash}\n").as_bytes(),
            b"",
        );
        let mut arguments = fixture.startup_arguments(&alternate_hash, false);
        arguments[2] = alternate.into_os_string();
        let result = fixture.run(&arguments, Some(&WRAPPING_KEY), true, OutputMode::Capture);
        assert_result(&result, 1, KEY_PROMPT, format!("{expected}\n").as_bytes());
        assert_eq!(fs::read(&fixture.credentials).unwrap(), saved);
    }
    fixture.check(&hash);
}

#[test]
fn startup_credentials_key_lengths_output_loss_and_existing_content_require_explicit_confirmation()
{
    let fixture = StartupCredentialsFixture::new();
    let seal = fixture.seal_arguments();
    let bytes = StartupCredentialsFixture::seal_input();
    for length in [0, 31, 32, 63] {
        let result = fixture.run(&seal, Some(&bytes[..length]), true, OutputMode::Capture);
        assert_result(&result, 1, b"", b"invalid_authorization_key\n");
        assert!(!fixture.credentials.exists());
    }
    let mut extra = zeroize::Zeroizing::new(bytes.to_vec());
    extra.push(0);
    let result = fixture.run(&seal, Some(&extra), false, OutputMode::Capture);
    assert_result(&result, 1, b"", b"invalid_authorization_key\n");
    assert!(!fixture.credentials.exists());
    let non_pipe = fixture.run(&seal, None, true, OutputMode::Capture);
    assert_result(&non_pipe, 1, b"", b"authorization_key_requires_pipe\n");

    let mut reused = zeroize::Zeroizing::new([0; 64]);
    reused[..32].copy_from_slice(&WRAPPING_KEY);
    reused[32..].copy_from_slice(&WRAPPING_KEY);
    let same_key = fixture.run(&seal, Some(reused.as_ref()), true, OutputMode::Capture);
    assert_result(&same_key, 1, b"", b"startup_credentials_key_reuse\n");
    assert!(!fixture.credentials.exists());

    let lost = fixture.run(&seal, Some(bytes.as_ref()), true, OutputMode::Disconnected);
    assert_result(&lost, 1, b"", b"startup_credentials_unknown\n");
    let retained = file_identity(&fixture.credentials);
    let hash = fixture.seal();
    assert_eq!(file_identity(&fixture.credentials), retained);
    let same_key = fixture.run(&seal, Some(reused.as_ref()), true, OutputMode::Capture);
    assert_result(&same_key, 1, b"", b"startup_credentials_key_reuse\n");
    assert_eq!(file_identity(&fixture.credentials), retained);
    let mut different = seal.clone();
    different[6] = "b".repeat(64).into();
    let refused = fixture.run(&different, Some(bytes.as_ref()), true, OutputMode::Capture);
    assert_result(&refused, 1, b"", b"startup_credentials_exists\n");
    assert_eq!(file_identity(&fixture.credentials), retained);

    let check = fixture.startup_arguments(&hash, false);
    for length in [0, 31] {
        let short = fixture.run(
            &check,
            Some(&WRAPPING_KEY[..length]),
            true,
            OutputMode::Capture,
        );
        assert_result(
            &short,
            1,
            KEY_PROMPT,
            b"invalid_startup_provider_response\n",
        );
    }
    let mut extra = zeroize::Zeroizing::new(Vec::from(WRAPPING_KEY));
    extra.push(0);
    let surplus = fixture.run(&check, Some(&extra), false, OutputMode::Capture);
    assert_result(
        &surplus,
        1,
        KEY_PROMPT,
        b"invalid_startup_provider_response\n",
    );
    let non_pipe = fixture.run(&check, None, true, OutputMode::Capture);
    assert_result(
        &non_pipe,
        1,
        KEY_PROMPT,
        b"startup_provider_requires_pipe\n",
    );
    fixture.check(&hash);
    assert_eq!(file_identity(&fixture.credentials), retained);
}

#[test]
fn startup_credentials_rejects_mixed_argument_forms_before_requesting_keys_or_touching_missing_files()
 {
    let fixture = StartupCredentialsFixture::new();
    let hash = fixture.seal();
    let check = fixture.startup_arguments(&hash, false);
    let mut old_trust = check.clone();
    old_trust.extend([
        fixture.startup.trusted_key().into(),
        fixture.startup.configuration_hash().into(),
    ]);
    let mut old_state = check.clone();
    old_state.splice(
        1..1,
        [
            "--authorization-state".into(),
            fixture.state.clone().into_os_string(),
            fixture.state_hash.clone().into(),
        ],
    );
    let mut missing = check.clone();
    missing.pop();
    let mut missing_bad_hash = missing.clone();
    missing_bad_hash[3] = "invalid".into();
    let mut missing_bad_deployment = missing.clone();
    missing_bad_deployment[4] = hex(&[0; 16]).into();
    let mut surplus = fixture.seal_arguments();
    surplus.push("extra".into());
    fs::remove_file(&fixture.credentials).unwrap();
    for arguments in [
        old_trust,
        old_state,
        missing,
        missing_bad_hash,
        missing_bad_deployment,
        surplus,
    ] {
        let result = fixture.run(&arguments, Some(&[]), false, OutputMode::Capture);
        assert_eq!(result.0.status.code(), Some(1));
        assert!(result.0.stdout.is_empty());
        assert!(result.0.stderr.starts_with(b"usage: ekdys-server "));
        assert!(result.0.stderr.len() <= 1024);
    }
    let hash = fixture.seal();
    fixture.check(&hash);
}

#[test]
fn rewrapped_credentials_uses_the_new_unlocking_key_preserves_source_and_confirms_without_rewriting()
 {
    let fixture = StartupCredentialsFixture::new();
    let hash = fixture.seal();
    fixture.check(&hash);
    let protected = [
        fixture.credentials.clone(),
        fixture.startup.0.join("credentials.json"),
        fixture.startup.checkpoint_path(),
        fixture.state.clone(),
    ];
    let before = protected.each_ref().map(|path| file_identity(path));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(fixture.startup.0.join("replacement"))
        .unwrap();
    let destination = fixture.startup.0.join("replacement/startup.enc");
    let arguments = fixture.transfer_arguments(
        "--rewrap-startup-credentials",
        &fixture.credentials,
        &hash,
        &destination,
    );
    let input = StartupCredentialsFixture::rewrap_input(&REPLACEMENT_KEY);
    let created = fixture.run(&arguments, Some(input.as_ref()), true, OutputMode::Capture);
    let ciphertext = fs::read(&destination).unwrap();
    assert_eq!(ciphertext.len(), 608);
    let replacement_hash = hex(ring::digest::digest(&ring::digest::SHA256, &ciphertext).as_ref());
    assert_result(
        &created,
        0,
        format!("startup_credentials_rewrapped {replacement_hash}\n").as_bytes(),
        b"",
    );
    assert_ne!(ciphertext, fs::read(&fixture.credentials).unwrap());
    let retained = file_identity(&destination);
    assert_eq!(retained.4 & 0o777, 0o600);
    assert_eq!(retained.5, 1);

    let mut check = fixture.startup_arguments(&replacement_hash, false);
    check[2] = destination.clone().into_os_string();
    let valid = fixture.run(&check, Some(&REPLACEMENT_KEY), true, OutputMode::Capture);
    assert_result(&valid, 0, b"startup_provider_required\nconfig_ok\n", b"");
    let old_key = fixture.run(&check, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_result(&old_key, 1, KEY_PROMPT, b"startup_credentials_integrity\n");
    let new_key = fixture.run(
        &fixture.startup_arguments(&hash, false),
        Some(&REPLACEMENT_KEY),
        true,
        OutputMode::Capture,
    );
    assert_result(&new_key, 1, KEY_PROMPT, b"startup_credentials_integrity\n");

    let confirmed = fixture.run(&arguments, Some(input.as_ref()), true, OutputMode::Capture);
    assert_result(
        &confirmed,
        0,
        format!("startup_credentials_rewrapped {replacement_hash}\n").as_bytes(),
        b"",
    );
    assert_eq!(file_identity(&destination), retained);
    assert_eq!(protected.each_ref().map(|path| file_identity(path)), before);
    // Rewrapping protects the same data key. The original package and old key
    // remain usable; this operation cannot claim old-copy or data-key revocation.
    fixture.check(&hash);
    let recovered = fixture.run(&check, Some(&REPLACEMENT_KEY), true, OutputMode::Capture);
    assert_result(
        &recovered,
        0,
        b"startup_provider_required\nconfig_ok\n",
        b"",
    );
}

#[test]
fn rewrap_input_refusals_and_lost_output_preserve_both_packages_until_explicit_confirmation() {
    let fixture = StartupCredentialsFixture::new();
    let hash = fixture.seal();
    let original = file_identity(&fixture.credentials);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(fixture.startup.0.join("replacement"))
        .unwrap();
    let destination = fixture.startup.0.join("replacement/startup.enc");
    let arguments = fixture.transfer_arguments(
        "--rewrap-startup-credentials",
        &fixture.credentials,
        &hash,
        &destination,
    );
    let mut missing = arguments.clone();
    missing.pop();
    missing[2] = "invalid".into();
    let mut surplus = arguments.clone();
    surplus.push("extra".into());
    for malformed in [missing, surplus] {
        let result = fixture.run(&malformed, Some(&[]), false, OutputMode::Capture);
        assert_eq!(result.0.status.code(), Some(1));
        assert!(result.0.stdout.is_empty());
        assert!(result.0.stderr.starts_with(b"usage: ekdys-server "));
        assert!(result.0.stderr.len() <= 1024);
    }
    for (index, value, error) in [
        (2, "invalid".to_owned(), "invalid_startup_credentials_hash"),
        (3, hex(&[0; 16]), "invalid_startup_credentials_deployment"),
    ] {
        let mut malformed = arguments.clone();
        malformed[index] = value.into();
        let result = fixture.run(&malformed, Some(&[]), false, OutputMode::Capture);
        assert_result(&result, 1, b"", format!("{error}\n").as_bytes());
    }

    let input = StartupCredentialsFixture::rewrap_input(&REPLACEMENT_KEY);
    for length in [0, 31, 32, 63] {
        let result = fixture.run(
            &arguments,
            Some(&input[..length]),
            true,
            OutputMode::Capture,
        );
        assert_result(
            &result,
            1,
            b"",
            if length < 32 {
                b"invalid_startup_provider_response\n"
            } else {
                b"invalid_authorization_key\n"
            },
        );
        assert!(!destination.exists());
    }
    let mut extra = zeroize::Zeroizing::new(input.to_vec());
    extra.push(0);
    let surplus = fixture.run(&arguments, Some(&extra), false, OutputMode::Capture);
    assert_result(&surplus, 1, b"", b"invalid_authorization_key\n");
    let non_pipe = fixture.run(&arguments, None, true, OutputMode::Capture);
    assert_result(&non_pipe, 1, b"", b"startup_provider_requires_pipe\n");
    for (replacement, error) in [
        (WRAPPING_KEY, "startup_credentials_key_unchanged"),
        (DATA_KEY, "startup_credentials_key_reuse"),
    ] {
        let keys = StartupCredentialsFixture::rewrap_input(&replacement);
        let result = fixture.run(&arguments, Some(keys.as_ref()), true, OutputMode::Capture);
        assert_result(&result, 1, b"", format!("{error}\n").as_bytes());
        assert!(!destination.exists());
    }
    assert_eq!(file_identity(&fixture.credentials), original);

    let lost = fixture.run(
        &arguments,
        Some(input.as_ref()),
        true,
        OutputMode::Disconnected,
    );
    assert_result(&lost, 1, b"", b"startup_credentials_unknown\n");
    let retained = file_identity(&destination);
    let replacement_hash = hex(ring::digest::digest(&ring::digest::SHA256, &retained.0).as_ref());
    let confirmed = fixture.run(&arguments, Some(input.as_ref()), true, OutputMode::Capture);
    assert_result(
        &confirmed,
        0,
        format!("startup_credentials_rewrapped {replacement_hash}\n").as_bytes(),
        b"",
    );
    assert_eq!(file_identity(&destination), retained);

    let alternate = fixture.startup.0.join("custody/different.enc");
    let mut seal = fixture.seal_arguments();
    seal[1] = alternate.clone().into_os_string();
    seal[6] = "a".repeat(64).into();
    let created = fixture.run(
        &seal,
        Some(StartupCredentialsFixture::seal_input().as_ref()),
        true,
        OutputMode::Capture,
    );
    let alternate_bytes = fs::read(&alternate).unwrap();
    let alternate_hash =
        hex(ring::digest::digest(&ring::digest::SHA256, &alternate_bytes).as_ref());
    assert_result(
        &created,
        0,
        format!("startup_credentials_sealed {alternate_hash}\n").as_bytes(),
        b"",
    );
    let alternate_identity = file_identity(&alternate);
    let mut third = arguments.clone();
    third[1] = alternate.clone().into_os_string();
    third[2] = alternate_hash.into();
    let refused = fixture.run(&third, Some(input.as_ref()), true, OutputMode::Capture);
    assert_result(&refused, 1, b"", b"startup_credentials_exists\n");
    assert_eq!(file_identity(&alternate), alternate_identity);
    for (index, value, error) in [
        (2, "b".repeat(64), "startup_credentials_mismatch"),
        (3, hex(&[32; 16]), "startup_credentials_integrity"),
    ] {
        let mut wrong_source = arguments.clone();
        wrong_source[index] = value.into();
        let result = fixture.run(
            &wrong_source,
            Some(input.as_ref()),
            true,
            OutputMode::Capture,
        );
        assert_result(&result, 1, b"", format!("{error}\n").as_bytes());
        assert_eq!(file_identity(&fixture.credentials), original);
        assert_eq!(file_identity(&destination), retained);
    }
    fixture.check(&hash);
    let mut check = fixture.startup_arguments(&replacement_hash, false);
    check[2] = destination.into_os_string();
    let recovered = fixture.run(&check, Some(&REPLACEMENT_KEY), true, OutputMode::Capture);
    assert_result(
        &recovered,
        0,
        b"startup_provider_required\nconfig_ok\n",
        b"",
    );
}

#[test]
fn updated_expectations_wait_for_explicit_state_recovery_and_preserve_the_original_snapshot() {
    let fixture = StartupCredentialsFixture::new();
    let hash = fixture.seal();
    let original = file_identity(&fixture.credentials);
    let candidate = fixture.prepare_state();
    let state_before = file_identity(&fixture.state);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(fixture.startup.0.join("updated"))
        .unwrap();
    let destination = fixture.startup.0.join("updated/startup.enc");
    let arguments = fixture.update_arguments(&hash, &destination, candidate.hash());
    let output = fixture.run(&arguments, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    let updated = file_identity(&destination);
    let updated_hash = hex(ring::digest::digest(&ring::digest::SHA256, &updated.0).as_ref());
    assert_result(
        &output,
        0,
        format!("startup_credentials_updated {updated_hash}\n").as_bytes(),
        b"",
    );
    assert_eq!(updated.0.len(), 608);
    assert_eq!(updated.4 & 0o777, 0o600);
    assert_eq!(updated.5, 1);
    assert_eq!(file_identity(&fixture.credentials), original);
    assert_eq!(file_identity(&fixture.state), state_before);

    // Retaining a prospective expectation does not publish the state owned by
    // another module. The candidate remains a separately retained input.
    let mut check = fixture.startup_arguments(&updated_hash, false);
    check[2] = destination.clone().into_os_string();
    let prospective = fixture.run(&check, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_result(
        &prospective,
        1,
        KEY_PROMPT,
        b"authorization_state_mismatch\n",
    );
    assert_eq!(file_identity(&fixture.state), state_before);
    // The recovery process consumes only the prospective snapshot's wrapping
    // key and the separately retained candidate, never the authorization key.
    let recover = fixture.recover_state_arguments(&destination, &updated_hash);
    let input = StartupCredentialsFixture::recovery_input(candidate.ciphertext());
    let recovered = fixture.run(&recover, Some(&input), true, OutputMode::Disconnected);
    assert_result(&recovered, 1, b"", b"authorization_state_unknown\n");
    let state_after = file_identity(&fixture.state);
    assert_ne!(state_after.0, state_before.0);
    let recovered = fixture.run(&recover, Some(&input), true, OutputMode::Capture);
    assert_result(
        &recovered,
        0,
        format!("authorization_state_recovered {}\n", candidate.hash()).as_bytes(),
        b"",
    );
    assert_eq!(file_identity(&fixture.state), state_after);
    let confirmed = fixture.run(&arguments, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_result(
        &confirmed,
        0,
        format!("startup_credentials_updated {updated_hash}\n").as_bytes(),
        b"",
    );
    assert_eq!(file_identity(&destination), updated);
    let current = fixture.run(&check, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_result(&current, 0, b"startup_provider_required\nconfig_ok\n", b"");
    let stale = fixture.run(
        &fixture.startup_arguments(&hash, false),
        Some(&WRAPPING_KEY),
        true,
        OutputMode::Capture,
    );
    assert_result(&stale, 1, KEY_PROMPT, b"authorization_state_mismatch\n");
    assert_eq!(file_identity(&fixture.credentials), original);
    assert_eq!(file_identity(&fixture.state), state_after);
}

#[test]
fn expectation_update_requires_exact_key_input_and_explicit_confirmation_after_lost_output() {
    let fixture = StartupCredentialsFixture::new();
    let hash = fixture.seal();
    let original = file_identity(&fixture.credentials);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(fixture.startup.0.join("updated"))
        .unwrap();
    let destination = fixture.startup.0.join("updated/startup.enc");
    let arguments = fixture.update_arguments(&hash, &destination, &"a".repeat(64));
    let mut missing = arguments.clone();
    missing.pop();
    missing[2] = "invalid".into();
    let mut surplus = arguments.clone();
    surplus.push("extra".into());
    for malformed in [missing, surplus] {
        let output = fixture.run(&malformed, Some(&[]), false, OutputMode::Capture);
        assert_eq!(output.0.status.code(), Some(1));
        assert!(output.0.stdout.is_empty());
        assert!(output.0.stderr.starts_with(b"usage: ekdys-server "));
        assert!(output.0.stderr.len() <= 1024);
    }
    for (index, value, error) in [
        (2, "invalid".to_owned(), "invalid_startup_credentials_hash"),
        (3, hex(&[0; 16]), "invalid_startup_credentials_deployment"),
        (5, "invalid".to_owned(), "invalid_configuration_hash"),
        (6, "invalid".to_owned(), "invalid_authorization_state_hash"),
    ] {
        let mut malformed = arguments.clone();
        malformed[index] = value.into();
        let output = fixture.run(&malformed, Some(&[]), false, OutputMode::Capture);
        assert_result(&output, 1, b"", format!("{error}\n").as_bytes());
        assert!(!destination.exists());
    }
    for length in [0, 31] {
        let output = fixture.run(
            &arguments,
            Some(&WRAPPING_KEY[..length]),
            true,
            OutputMode::Capture,
        );
        assert_result(&output, 1, b"", b"invalid_startup_provider_response\n");
        assert!(!destination.exists());
    }
    let mut extra = zeroize::Zeroizing::new(Vec::from(WRAPPING_KEY));
    extra.push(0);
    let surplus = fixture.run(&arguments, Some(&extra), false, OutputMode::Capture);
    assert_result(&surplus, 1, b"", b"invalid_startup_provider_response\n");
    let non_pipe = fixture.run(&arguments, None, true, OutputMode::Capture);
    assert_result(&non_pipe, 1, b"", b"startup_provider_requires_pipe\n");
    let wrong_key = fixture.run(
        &arguments,
        Some(&REPLACEMENT_KEY),
        true,
        OutputMode::Capture,
    );
    assert_result(&wrong_key, 1, b"", b"startup_credentials_integrity\n");
    assert!(!destination.exists());
    assert_eq!(file_identity(&fixture.credentials), original);

    let lost = fixture.run(
        &arguments,
        Some(&WRAPPING_KEY),
        true,
        OutputMode::Disconnected,
    );
    assert_result(&lost, 1, b"", b"startup_credentials_unknown\n");
    let retained = file_identity(&destination);
    let updated_hash = hex(ring::digest::digest(&ring::digest::SHA256, &retained.0).as_ref());
    let confirmed = fixture.run(&arguments, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_result(
        &confirmed,
        0,
        format!("startup_credentials_updated {updated_hash}\n").as_bytes(),
        b"",
    );
    assert_eq!(file_identity(&destination), retained);
    let mut third = arguments.clone();
    third[6] = "b".repeat(64).into();
    let refused = fixture.run(&third, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_result(&refused, 1, b"", b"startup_credentials_exists\n");
    let mut wrong_hash = arguments;
    wrong_hash[2] = "b".repeat(64).into();
    let refused = fixture.run(&wrong_hash, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_result(&refused, 1, b"", b"startup_credentials_mismatch\n");
    assert_eq!(file_identity(&fixture.credentials), original);
    assert_eq!(file_identity(&destination), retained);
    fixture.check(&hash);
}

#[test]
fn a_retained_fallback_recovery_can_be_rewrapped_after_normal_and_primary_sources_are_lost() {
    let fixture = StartupCredentialsFixture::new();
    let source_hash = fixture.seal();
    for name in [
        "primary-recovery",
        "fallback-recovery",
        "replacement-recovery",
        "fallback-restored",
    ] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(fixture.startup.0.join(name))
            .unwrap();
    }
    let primary = fixture.startup.0.join("primary-recovery/startup.enc");
    let fallback = fixture.startup.0.join("fallback-recovery/startup.enc");
    let destination = fixture.startup.0.join("replacement-recovery/startup.enc");
    let restored = fixture.startup.0.join("fallback-restored/startup.enc");
    let mut wrapping = zeroize::Zeroizing::new(WRAPPING_KEY);
    let mut primary_root = zeroize::Zeroizing::new(RECOVERY_KEY);
    let fallback_root = [97; 32];
    let replacement_root = [101; 32];
    for (path, root) in [(&primary, &*primary_root), (&fallback, &fallback_root)] {
        let arguments = fixture.transfer_arguments(
            "--prepare-startup-recovery",
            &fixture.credentials,
            &source_hash,
            path,
        );
        let mut input = zeroize::Zeroizing::new([0; 64]);
        input[..32].copy_from_slice(wrapping.as_ref());
        input[32..].copy_from_slice(root);
        let result = fixture.run(&arguments, Some(input.as_ref()), true, OutputMode::Capture);
        let selected = configuration_hash(std::str::from_utf8(&fs::read(path).unwrap()).unwrap());
        assert_result(
            &result,
            0,
            format!("startup_recovery_prepared {selected}\n").as_bytes(),
            b"",
        );
    }
    let primary_hash =
        configuration_hash(std::str::from_utf8(&fs::read(&primary).unwrap()).unwrap());
    let fallback_before = file_identity(&fallback);
    let fallback_hash = configuration_hash(std::str::from_utf8(&fallback_before.0).unwrap());
    let protected = [
        fixture.state.clone(),
        fixture.startup.0.join("credentials.json"),
        fixture.startup.checkpoint_path(),
    ];
    let protected_before = protected.each_ref().map(|path| file_identity(path));
    let mut input = zeroize::Zeroizing::new([0; 64]);
    input[..32].copy_from_slice(&fallback_root);
    input[32..].copy_from_slice(&replacement_root);
    let arguments = fixture.transfer_arguments(
        "--rewrap-startup-recovery",
        &fallback,
        &fallback_hash,
        &destination,
    );

    // The new operation accepts Recovery only, even under the correct normal
    // wrapping key. It cannot implicitly turn a normal source into a fallback.
    let normal = fixture.transfer_arguments(
        "--rewrap-startup-recovery",
        &fixture.credentials,
        &source_hash,
        &destination,
    );
    let normal_input = StartupCredentialsFixture::rewrap_input(&replacement_root);
    let refused = fixture.run(
        &normal,
        Some(normal_input.as_ref()),
        true,
        OutputMode::Capture,
    );
    assert_result(&refused, 1, b"", b"startup_credentials_integrity\n");
    fs::remove_file(&fixture.credentials).unwrap();
    fs::remove_file(&primary).unwrap();
    wrapping.fill(0);
    primary_root.fill(0);
    assert!(wrapping.iter().all(|byte| *byte == 0));
    assert!(primary_root.iter().all(|byte| *byte == 0));
    let missing = fixture.transfer_arguments(
        "--rewrap-startup-recovery",
        &primary,
        &primary_hash,
        &destination,
    );
    let missing_result = fixture.run(&missing, Some(input.as_ref()), true, OutputMode::Capture);
    assert_result(
        &missing_result,
        1,
        b"",
        b"startup_credentials_unavailable\n",
    );
    assert!(!destination.exists());

    for (first, second, error) in [
        (
            [0; 32],
            replacement_root,
            b"startup_provider_key_invalid\n".as_slice(),
        ),
        (
            fallback_root,
            [0; 32],
            b"startup_credentials_key_invalid\n".as_slice(),
        ),
        (
            fallback_root,
            fallback_root,
            b"startup_credentials_key_unchanged\n".as_slice(),
        ),
        (
            fallback_root,
            DATA_KEY,
            b"startup_credentials_key_reuse\n".as_slice(),
        ),
    ] {
        let mut rejected_input = zeroize::Zeroizing::new([0; 64]);
        rejected_input[..32].copy_from_slice(&first);
        rejected_input[32..].copy_from_slice(&second);
        let refused = fixture.run(
            &arguments,
            Some(rejected_input.as_ref()),
            true,
            OutputMode::Capture,
        );
        assert_result(&refused, 1, b"", error);
        assert!(!destination.exists());
        assert_eq!(file_identity(&fallback), fallback_before);
    }
    let mut wrong_purpose = zeroize::Zeroizing::new(
        provider_response(4, 1, &DEPLOYMENT, &fallback_hash, &fallback_root).to_vec(),
    );
    wrong_purpose.extend_from_slice(&replacement_root);
    let refused = fixture.run_raw(&arguments, Some(&wrong_purpose), true, OutputMode::Capture);
    assert_result(&refused, 1, b"", b"startup_provider_purpose\n");
    let short = fixture.run(&arguments, Some(&input[..63]), true, OutputMode::Capture);
    assert_result(&short, 1, b"", b"invalid_authorization_key\n");
    let mut surplus = zeroize::Zeroizing::new(input.to_vec());
    surplus.push(0);
    let refused = fixture.run(&arguments, Some(&surplus), false, OutputMode::Capture);
    assert_result(&refused, 1, b"", b"invalid_authorization_key\n");
    let mut wrong_hash = arguments.clone();
    wrong_hash[2] = "b".repeat(64).into();
    let refused = fixture.run(&wrong_hash, Some(input.as_ref()), true, OutputMode::Capture);
    assert_result(&refused, 1, b"", b"startup_credentials_mismatch\n");
    let mut wrong_deployment = arguments.clone();
    wrong_deployment[3] = hex(&[32; 16]).into();
    let refused = fixture.run(
        &wrong_deployment,
        Some(input.as_ref()),
        true,
        OutputMode::Capture,
    );
    assert_result(&refused, 1, b"", b"startup_credentials_integrity\n");
    let mut same_directory = arguments.clone();
    same_directory[4] = fallback
        .parent()
        .unwrap()
        .join("other.enc")
        .into_os_string();
    let refused = fixture.run(
        &same_directory,
        Some(input.as_ref()),
        true,
        OutputMode::Capture,
    );
    assert_result(&refused, 1, b"", b"startup_credentials_invalid_target\n");
    let directory_owner = fs::File::open(fallback.parent().unwrap()).unwrap();
    directory_owner.try_lock().unwrap();
    let refused = fixture.run(&arguments, Some(input.as_ref()), true, OutputMode::Capture);
    assert_result(&refused, 1, b"", b"startup_credentials_busy\n");
    drop(directory_owner);
    assert!(!destination.exists());
    fixture.startup.write(
        "replacement-recovery/startup.enc",
        "a".repeat(608).as_bytes(),
        0o600,
    );
    let third = file_identity(&destination);
    let refused = fixture.run(&arguments, Some(input.as_ref()), true, OutputMode::Capture);
    assert_result(&refused, 1, b"", b"startup_credentials_integrity\n");
    assert_eq!(file_identity(&destination), third);
    fs::remove_file(&destination).unwrap();

    let lost = fixture.run(
        &arguments,
        Some(input.as_ref()),
        true,
        OutputMode::Disconnected,
    );
    assert_result(&lost, 1, b"", b"startup_credentials_unknown\n");
    let retained = file_identity(&destination);
    let replacement_hash = configuration_hash(std::str::from_utf8(&retained.0).unwrap());
    let confirmed = fixture.run(&arguments, Some(input.as_ref()), true, OutputMode::Capture);
    assert_result(
        &confirmed,
        0,
        format!("startup_recovery_rewrapped {replacement_hash}\n").as_bytes(),
        b"",
    );
    assert_eq!(file_identity(&destination), retained);
    assert_eq!(file_identity(&fallback), fallback_before);
    assert_eq!(
        protected.each_ref().map(|path| file_identity(path)),
        protected_before
    );

    // The replacement is still Recovery, and only explicit recovery produces a
    // normal startup snapshot. Saved choices do not become runtime approval.
    let mut check_recovery = fixture.startup_arguments(&replacement_hash, false);
    check_recovery[2] = destination.clone().into_os_string();
    let refused = fixture.run(
        &check_recovery,
        Some(&replacement_root),
        true,
        OutputMode::Capture,
    );
    assert_result(&refused, 1, KEY_PROMPT, b"startup_credentials_integrity\n");
    let recover = fixture.transfer_arguments(
        "--recover-startup-credentials",
        &destination,
        &replacement_hash,
        &restored,
    );
    let mut recover_input = zeroize::Zeroizing::new([0; 64]);
    recover_input[..32].copy_from_slice(&replacement_root);
    recover_input[32..].copy_from_slice(&REPLACEMENT_KEY);
    let recovered = fixture.run(
        &recover,
        Some(recover_input.as_ref()),
        true,
        OutputMode::Capture,
    );
    let restored_hash =
        configuration_hash(std::str::from_utf8(&fs::read(&restored).unwrap()).unwrap());
    assert_result(
        &recovered,
        0,
        format!("startup_credentials_recovered {restored_hash}\n").as_bytes(),
        b"",
    );
    let mut check = fixture.startup_arguments(&restored_hash, false);
    check[2] = restored.into_os_string();
    let valid = fixture.run(&check, Some(&REPLACEMENT_KEY), true, OutputMode::Capture);
    assert_result(&valid, 0, b"startup_provider_required\nconfig_ok\n", b"");
    assert!(!fixture.credentials.exists());
    assert!(!primary.exists());
    assert_eq!(file_identity(&destination), retained);
}

#[test]
fn independent_recovery_requires_exact_key_frames_and_confirms_lost_output_without_rewriting() {
    let fixture = StartupCredentialsFixture::new();
    let source_hash = fixture.seal();
    let protected = [
        fixture.credentials.clone(),
        fixture.startup.0.join("credentials.json"),
        fixture.startup.checkpoint_path(),
        fixture.state.clone(),
    ];
    let before = protected.each_ref().map(|path| file_identity(path));
    for name in ["recovery", "restored"] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(fixture.startup.0.join(name))
            .unwrap();
    }
    let recovery = fixture.startup.0.join("recovery/startup.enc");
    let destination = fixture.startup.0.join("restored/startup.enc");
    let prepare = fixture.transfer_arguments(
        "--prepare-startup-recovery",
        &fixture.credentials,
        &source_hash,
        &recovery,
    );
    let prepare_input = StartupCredentialsFixture::rewrap_input(&RECOVERY_KEY);
    let lost = fixture.run(
        &prepare,
        Some(prepare_input.as_ref()),
        true,
        OutputMode::Disconnected,
    );
    assert_result(&lost, 1, b"", b"startup_credentials_unknown\n");
    let retained_recovery = file_identity(&recovery);
    assert_eq!(retained_recovery.0.len(), 608);
    assert_eq!(retained_recovery.4 & 0o777, 0o600);
    assert_eq!(retained_recovery.5, 1);
    let recovery_hash = configuration_hash(std::str::from_utf8(&retained_recovery.0).unwrap());
    let confirmed = fixture.run(
        &prepare,
        Some(prepare_input.as_ref()),
        true,
        OutputMode::Capture,
    );
    assert_result(
        &confirmed,
        0,
        format!("startup_recovery_prepared {recovery_hash}\n").as_bytes(),
        b"",
    );
    assert_eq!(file_identity(&recovery), retained_recovery);

    let recover = fixture.transfer_arguments(
        "--recover-startup-credentials",
        &recovery,
        &recovery_hash,
        &destination,
    );
    let mut recovery_input = zeroize::Zeroizing::new([0; 64]);
    recovery_input[..32].copy_from_slice(&RECOVERY_KEY);
    recovery_input[32..].copy_from_slice(&REPLACEMENT_KEY);
    let wrong_purpose = provider_response(1, 1, &DEPLOYMENT, &recovery_hash, &RECOVERY_KEY);
    let mut wrong_input = zeroize::Zeroizing::new(wrong_purpose.to_vec());
    wrong_input.extend_from_slice(&REPLACEMENT_KEY);
    let refused = fixture.run_raw(&recover, Some(&wrong_input), true, OutputMode::Capture);
    assert_result(&refused, 1, b"", b"startup_provider_purpose\n");
    assert!(!destination.exists());
    assert_eq!(file_identity(&recovery), retained_recovery);
    assert_eq!(protected.each_ref().map(|path| file_identity(path)), before);
    for (arguments, input) in [(&prepare, &prepare_input), (&recover, &recovery_input)] {
        let mut missing = arguments.to_vec();
        missing.pop();
        missing[2] = "invalid".into();
        let mut surplus = arguments.to_vec();
        surplus.push("extra".into());
        for malformed in [missing, surplus] {
            // The pipe deliberately stays open. Syntax errors must precede
            // secret reads and must not wait for an input EOF.
            let result = fixture.run(&malformed, Some(&[]), false, OutputMode::Capture);
            assert_eq!(result.0.status.code(), Some(1));
            assert!(result.0.stdout.is_empty());
            assert!(result.0.stderr.starts_with(b"usage: ekdys-server "));
            assert!(result.0.stderr.len() <= 1024);
        }
        let short = fixture.run(arguments, Some(&input[..63]), true, OutputMode::Capture);
        assert_result(&short, 1, b"", b"invalid_authorization_key\n");
        let mut extra = zeroize::Zeroizing::new(input.to_vec());
        extra.push(0);
        let surplus = fixture.run(arguments, Some(&extra), false, OutputMode::Capture);
        assert_result(&surplus, 1, b"", b"invalid_authorization_key\n");
        let non_pipe = fixture.run(arguments, None, true, OutputMode::Capture);
        assert_result(&non_pipe, 1, b"", b"startup_provider_requires_pipe\n");
        for second in [&input[..32], DATA_KEY.as_slice()] {
            let mut reused = zeroize::Zeroizing::new(**input);
            reused[32..].copy_from_slice(second);
            let refused = fixture.run(arguments, Some(reused.as_ref()), true, OutputMode::Capture);
            assert_result(&refused, 1, b"", b"startup_credentials_key_reuse\n");
        }
        assert_eq!(file_identity(&recovery), retained_recovery);
        assert!(!destination.exists());
        assert_eq!(protected.each_ref().map(|path| file_identity(path)), before);
    }

    // Neither a normal startup nor its ordinary rewrap can consume the
    // independent recovery purpose, even with the correct recovery key.
    let mut check_recovery = fixture.startup_arguments(&recovery_hash, false);
    check_recovery[2] = recovery.clone().into_os_string();
    let refused = fixture.run(
        &check_recovery,
        Some(&RECOVERY_KEY),
        true,
        OutputMode::Capture,
    );
    assert_result(&refused, 1, KEY_PROMPT, b"startup_credentials_integrity\n");
    let rewrap_recovery = fixture.transfer_arguments(
        "--rewrap-startup-credentials",
        &recovery,
        &recovery_hash,
        &destination,
    );
    let refused = fixture.run(
        &rewrap_recovery,
        Some(recovery_input.as_ref()),
        true,
        OutputMode::Capture,
    );
    assert_result(&refused, 1, b"", b"startup_credentials_integrity\n");
    let recover_normal = fixture.transfer_arguments(
        "--recover-startup-credentials",
        &fixture.credentials,
        &source_hash,
        &destination,
    );
    let normal_input = StartupCredentialsFixture::rewrap_input(&REPLACEMENT_KEY);
    let refused = fixture.run(
        &recover_normal,
        Some(normal_input.as_ref()),
        true,
        OutputMode::Capture,
    );
    assert_result(&refused, 1, b"", b"startup_credentials_integrity\n");
    assert!(!destination.exists());

    let mut wrong_pin = recover.clone();
    wrong_pin[2] = "b".repeat(64).into();
    let refused = fixture.run(
        &wrong_pin,
        Some(recovery_input.as_ref()),
        true,
        OutputMode::Capture,
    );
    assert_result(&refused, 1, b"", b"startup_credentials_mismatch\n");
    let mut wrong_key = zeroize::Zeroizing::new(*recovery_input);
    wrong_key[0] ^= 1;
    let refused = fixture.run(
        &recover,
        Some(wrong_key.as_ref()),
        true,
        OutputMode::Capture,
    );
    assert_result(&refused, 1, b"", b"startup_credentials_integrity\n");
    assert!(!destination.exists());

    let lost = fixture.run(
        &recover,
        Some(recovery_input.as_ref()),
        true,
        OutputMode::Disconnected,
    );
    assert_result(&lost, 1, b"", b"startup_credentials_unknown\n");
    let restored = file_identity(&destination);
    assert_eq!(restored.0.len(), 608);
    assert_eq!(restored.4 & 0o777, 0o600);
    assert_eq!(restored.5, 1);
    let restored_hash = configuration_hash(std::str::from_utf8(&restored.0).unwrap());
    let confirmed = fixture.run(
        &recover,
        Some(recovery_input.as_ref()),
        true,
        OutputMode::Capture,
    );
    assert_result(
        &confirmed,
        0,
        format!("startup_credentials_recovered {restored_hash}\n").as_bytes(),
        b"",
    );
    assert_eq!(file_identity(&destination), restored);
    assert_eq!(file_identity(&recovery), retained_recovery);
    assert_eq!(protected.each_ref().map(|path| file_identity(path)), before);
    let mut check = fixture.startup_arguments(&restored_hash, false);
    check[2] = destination.into_os_string();
    let valid = fixture.run(&check, Some(&REPLACEMENT_KEY), true, OutputMode::Capture);
    assert_result(&valid, 0, b"startup_provider_required\nconfig_ok\n", b"");
    for key in [&WRAPPING_KEY, &RECOVERY_KEY] {
        let refused = fixture.run(&check, Some(key), true, OutputMode::Capture);
        assert_result(&refused, 1, KEY_PROMPT, b"startup_credentials_integrity\n");
    }
    for bytes in [&retained_recovery.0, &restored.0] {
        for key in [&WRAPPING_KEY, &RECOVERY_KEY, &REPLACEMENT_KEY, &DATA_KEY] {
            let encoded = zeroize::Zeroizing::new(hex(key));
            for secret in [key.as_slice(), encoded.as_bytes()] {
                assert!(!bytes.windows(secret.len()).any(|value| value == secret));
            }
        }
    }
}
