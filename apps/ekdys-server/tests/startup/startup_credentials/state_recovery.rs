use super::*;
use ekdys_server::{
    authorization::sealed::AuthorizationKey,
    authorization::state::{AuthorizationStateStore, StateCandidate},
    bootstrap::credentials::{BootstrapConfiguration, BootstrapTrust},
};

struct PendingState {
    fixture: StartupCredentialsFixture,
    candidate: StateCandidate,
    snapshot: PathBuf,
    snapshot_hash: String,
}

impl PendingState {
    fn new(sealed: bool) -> Self {
        let mut fixture = StartupCredentialsFixture::new();
        if sealed {
            let raw = fs::read_to_string(fixture.startup.0.join("credentials.json")).unwrap();
            let envelope: serde_json::Value = serde_json::from_str(&raw).unwrap();
            let mut payload: serde_json::Value =
                serde_json::from_str(envelope["payload"].as_str().unwrap()).unwrap();
            let trust = BootstrapTrust::from_hex(
                fixture.startup.trusted_key(),
                fixture.startup.configuration_hash(),
            )
            .unwrap();
            let configuration = BootstrapConfiguration::from_json(&raw, &trust).unwrap();
            let key = AuthorizationKey::new(zeroize::Zeroizing::new(DATA_KEY));
            payload["authorization"] =
                serde_json::json!({"sealed":configuration.seal_authorization(&key, 1).unwrap()});
            let payload = payload.to_string();
            let (configuration, root) = signed_configuration(&payload);
            fixture.startup.1 = root;
            fixture.startup.2 = configuration_hash(&payload);
            fixture
                .startup
                .write("credentials.json", configuration.as_bytes(), 0o600);
            fixture
                .startup
                .write_checkpoint(fixture.startup.configuration_hash());
        }
        let source_hash = fixture.seal();
        let candidate = fixture.prepare_state();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(fixture.startup.0.join("updated"))
            .unwrap();
        let snapshot = fixture.startup.0.join("updated/startup.enc");
        let updated = fixture.run(
            &fixture.update_arguments(&source_hash, &snapshot, candidate.hash()),
            Some(&WRAPPING_KEY),
            true,
            OutputMode::Capture,
        );
        let bytes = fs::read(&snapshot).unwrap();
        let snapshot_hash = hex(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref());
        assert_result(
            &updated,
            0,
            format!("startup_credentials_updated {snapshot_hash}\n").as_bytes(),
            b"",
        );
        Self {
            fixture,
            candidate,
            snapshot,
            snapshot_hash,
        }
    }

    fn arguments(&self) -> Vec<OsString> {
        self.fixture
            .recover_state_arguments(&self.snapshot, &self.snapshot_hash)
    }

    fn input(&self) -> zeroize::Zeroizing<Vec<u8>> {
        StartupCredentialsFixture::recovery_input(self.candidate.ciphertext())
    }

    fn refuse(&self, arguments: &[OsString], input: Option<&[u8]>, close: bool, error: &str) {
        let paths = [
            self.fixture.startup.0.join("credentials.json"),
            self.fixture.startup.checkpoint_path(),
            self.fixture.state.clone(),
            self.fixture.credentials.clone(),
            self.snapshot.clone(),
        ];
        let before = paths.each_ref().map(|path| file_identity(path));
        let result = self
            .fixture
            .run(arguments, input, close, OutputMode::Capture);
        assert_result(&result, 1, b"", format!("{error}\n").as_bytes());
        assert_eq!(paths.each_ref().map(|path| file_identity(path)), before);
    }

    fn variant(
        &self,
        name: &str,
        change: Option<(usize, OsString)>,
        authorization_key: &[u8; 32],
    ) -> (PathBuf, String) {
        let path = self.fixture.startup.0.join("updated").join(name);
        let mut arguments = self.fixture.seal_arguments();
        arguments[1] = path.clone().into_os_string();
        arguments[6] = self.candidate.hash().into();
        if let Some((index, value)) = change {
            arguments[index] = value;
        }
        let mut input = zeroize::Zeroizing::new([0; 64]);
        input[..32].copy_from_slice(&WRAPPING_KEY);
        input[32..].copy_from_slice(authorization_key);
        let output = self
            .fixture
            .run(&arguments, Some(input.as_ref()), true, OutputMode::Capture);
        let identity = file_identity(&path);
        let hash = hex(ring::digest::digest(&ring::digest::SHA256, &identity.0).as_ref());
        assert_result(
            &output,
            0,
            format!("startup_credentials_sealed {hash}\n").as_bytes(),
            b"",
        );
        (path, hash)
    }

    fn recover(&self) {
        let result = self.fixture.run(
            &self.arguments(),
            Some(&self.input()),
            true,
            OutputMode::Capture,
        );
        assert_result(
            &result,
            0,
            format!("authorization_state_recovered {}\n", self.candidate.hash()).as_bytes(),
            b"",
        );
        let mut check = self.fixture.startup_arguments(&self.snapshot_hash, false);
        check[2] = self.snapshot.clone().into_os_string();
        let result = self
            .fixture
            .run(&check, Some(&WRAPPING_KEY), true, OutputMode::Capture);
        assert_result(&result, 0, b"startup_provider_required\nconfig_ok\n", b"");
    }
}

#[test]
fn protected_state_recovery_requires_exact_candidate_and_selected_old_and_new_expectations() {
    let pending = PendingState::new(false);
    let arguments = pending.arguments();
    let input = pending.input();
    let mut missing = arguments.clone();
    missing.pop();
    missing[3] = "invalid".into();
    let mut surplus = arguments.clone();
    surplus.push(pending.candidate.hash().into());
    for malformed in [missing, surplus] {
        let output = pending
            .fixture
            .run(&malformed, Some(&[]), false, OutputMode::Capture);
        assert_eq!(output.0.status.code(), Some(1));
        assert!(output.0.stdout.is_empty());
        assert!(output.0.stderr.starts_with(b"usage: ekdys-server "));
        assert!(output.0.stderr.len() <= 1024);
    }
    for (index, value, error) in [
        (3, "invalid".to_owned(), "invalid_startup_credentials_hash"),
        (4, hex(&[0; 16]), "invalid_startup_credentials_deployment"),
        (8, "invalid".to_owned(), "invalid_authorization_state_hash"),
    ] {
        let mut malformed = arguments.clone();
        malformed[index] = value.into();
        pending.refuse(&malformed, Some(&[]), false, error);
    }
    for (length, error) in [
        (0, "invalid_startup_provider_response"),
        (31, "invalid_startup_provider_response"),
        (32, "invalid_publication_input"),
        (33, "invalid_authorization_state"),
        (input.len() - 1, "invalid_authorization_state"),
    ] {
        pending.refuse(&arguments, Some(&input[..length]), true, error);
    }
    let mut extra = zeroize::Zeroizing::new(input.to_vec());
    extra.push(b'\n');
    pending.refuse(&arguments, Some(&extra), false, "invalid_publication_input");
    pending.refuse(&arguments, None, true, "startup_provider_requires_pipe");
    let mut corrupt = zeroize::Zeroizing::new(input.to_vec());
    corrupt[32] = if corrupt[32] == b'a' { b'b' } else { b'a' };
    pending.refuse(
        &arguments,
        Some(&corrupt),
        true,
        "authorization_state_mismatch",
    );
    corrupt[32] = b'G';
    pending.refuse(
        &arguments,
        Some(&corrupt),
        true,
        "invalid_authorization_state",
    );
    corrupt[32] = 0xff;
    pending.refuse(
        &arguments,
        Some(&corrupt),
        true,
        "invalid_authorization_state",
    );
    for (index, value, error) in [
        (3, "b".repeat(64), "startup_credentials_mismatch"),
        (4, hex(&[32; 16]), "startup_credentials_integrity"),
        (
            8,
            pending.candidate.hash().to_owned(),
            "authorization_state_transition_invalid",
        ),
        (8, "b".repeat(64), "authorization_state_transition_invalid"),
    ] {
        let mut wrong = arguments.clone();
        wrong[index] = value.into();
        pending.refuse(&wrong, Some(&input), true, error);
    }
    let mut wrong_key = zeroize::Zeroizing::new(input.to_vec());
    wrong_key[0] ^= 1;
    pending.refuse(
        &arguments,
        Some(&wrong_key),
        true,
        "startup_credentials_integrity",
    );
    let original_bytes = fs::read(&pending.fixture.credentials).unwrap();
    let original_hash = hex(ring::digest::digest(&ring::digest::SHA256, &original_bytes).as_ref());
    let old_snapshot = pending
        .fixture
        .recover_state_arguments(&pending.fixture.credentials, &original_hash);
    pending.refuse(
        &old_snapshot,
        Some(&input),
        true,
        "authorization_state_transition_invalid",
    );
    let (wrong, wrong_hash) =
        pending.variant("wrong-new.enc", Some((6, "c".repeat(64).into())), &DATA_KEY);
    pending.refuse(
        &pending.fixture.recover_state_arguments(&wrong, &wrong_hash),
        Some(&input),
        true,
        "authorization_state_mismatch",
    );
    pending.recover();

    // A later legitimate decision is a third on-disk state, even when it
    // repeats the same lock value. Replaying the old retained successor must
    // preserve this newer revision rather than reinstalling its earlier state.
    let trust = BootstrapTrust::from_hex(
        pending.fixture.startup.trusted_key(),
        pending.fixture.startup.configuration_hash(),
    )
    .unwrap();
    let configuration = BootstrapConfiguration::from_json(
        &fs::read_to_string(pending.fixture.startup.0.join("credentials.json")).unwrap(),
        &trust,
    )
    .unwrap();
    let binding = configuration.authorization_state_binding().unwrap();
    let key = AuthorizationKey::new(zeroize::Zeroizing::new(DATA_KEY));
    let mut owner = AuthorizationStateStore::load(
        &pending.fixture.state,
        pending.candidate.hash(),
        &key,
        &binding,
    )
    .unwrap();
    let later = owner.prepare(false, &key).unwrap();
    owner.commit(&later, &key).unwrap();
    drop(owner);
    drop(key);
    assert_ne!(later.hash(), pending.candidate.hash());
    assert_ne!(later.hash(), pending.fixture.state_hash);
    pending.refuse(
        &arguments,
        Some(&input),
        true,
        "authorization_state_mismatch",
    );
}

#[test]
fn protected_state_recovery_authenticates_original_policy_and_owner_boundaries_then_recovers() {
    let pending = PendingState::new(true);
    let arguments = pending.arguments();
    let input = pending.input();
    for (name, change, authorization, error) in [
        (
            "wrong-root.enc",
            Some((3, "b".repeat(64).into())),
            DATA_KEY,
            "credential_checkpoint_mismatch",
        ),
        (
            "wrong-id.enc",
            Some((5, hex(&[30; 16]).into())),
            DATA_KEY,
            "startup_credentials_state_mismatch",
        ),
        (
            "wrong-policy-key.enc",
            None,
            REPLACEMENT_KEY,
            "authorization_integrity",
        ),
    ] {
        let (path, hash) = pending.variant(name, change, &authorization);
        pending.refuse(
            &pending.fixture.recover_state_arguments(&path, &hash),
            Some(&input),
            true,
            error,
        );
    }
    let checkpoint = pending.fixture.startup.checkpoint_path();
    let checkpoint_bytes = fs::read(&checkpoint).unwrap();
    pending.fixture.startup.write_checkpoint(&"c".repeat(64));
    pending.refuse(
        &arguments,
        Some(&input),
        true,
        "credential_checkpoint_mismatch",
    );
    fs::write(&checkpoint, checkpoint_bytes).unwrap();

    let directory = fs::File::open(pending.snapshot.parent().unwrap()).unwrap();
    directory.lock().unwrap();
    pending.refuse(&arguments, Some(&input), true, "startup_credentials_busy");
    drop(directory);
    let directory = fs::File::open(pending.fixture.state.parent().unwrap()).unwrap();
    directory.lock().unwrap();
    pending.refuse(&arguments, Some(&input), true, "authorization_state_busy");
    drop(directory);
    let alias = pending.fixture.startup.0.join("snapshot-alias");
    std::os::unix::fs::symlink(pending.snapshot.parent().unwrap(), &alias).unwrap();
    let mut aliased = arguments.clone();
    aliased[5] = alias.join("current.enc").into_os_string();
    pending.refuse(
        &aliased,
        Some(&[]),
        false,
        "startup_credentials_invalid_target",
    );

    fs::DirBuilder::new()
        .mode(0o700)
        .create(pending.fixture.startup.0.join("recovery"))
        .unwrap();
    let recovery = pending.fixture.startup.0.join("recovery/startup.enc");
    let prepared = pending.fixture.run(
        &pending.fixture.transfer_arguments(
            "--prepare-startup-recovery",
            &pending.snapshot,
            &pending.snapshot_hash,
            &recovery,
        ),
        Some(StartupCredentialsFixture::rewrap_input(&RECOVERY_KEY).as_ref()),
        true,
        OutputMode::Capture,
    );
    let bytes = fs::read(&recovery).unwrap();
    let hash = hex(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref());
    assert_result(
        &prepared,
        0,
        format!("startup_recovery_prepared {hash}\n").as_bytes(),
        b"",
    );
    let mut recovery_input = pending.input();
    recovery_input[..32].copy_from_slice(&RECOVERY_KEY);
    pending.refuse(
        &pending.fixture.recover_state_arguments(&recovery, &hash),
        Some(&recovery_input),
        true,
        "startup_credentials_integrity",
    );
    pending.recover();
}
