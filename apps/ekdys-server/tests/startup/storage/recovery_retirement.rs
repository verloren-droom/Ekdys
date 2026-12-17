//! Replace a lost independent recovery root through a healthy authenticated
//! source, retire only its selected old ciphertext, then recover real storage.

use super::*;

fn prepare_recovery(
    fixture: &ProtectedFixture,
    source: &ProtectedSnapshot,
    relative: &str,
    root: &[u8; 32],
) -> ProtectedSnapshot {
    let path = fixture.storage.startup.0.join(relative);
    let output = fixture.transfer_cli(
        "--prepare-startup-recovery",
        source,
        &path,
        &fixture.wrapping_key,
        root,
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let hash = identity(&path).sha256;
    assert_eq!(
        output.stdout,
        format!("startup_recovery_prepared {hash}\n").as_bytes()
    );
    ProtectedSnapshot { path, hash }
}

fn retire(
    fixture: &ProtectedFixture,
    source: &ProtectedSnapshot,
    replacement: &ProtectedSnapshot,
    obsolete: &ProtectedSnapshot,
    recovery_root: &[u8; 32],
    expected_error: Option<&str>,
) {
    let before: Vec<_> = [
        source.path.clone(),
        replacement.path.clone(),
        obsolete.path.clone(),
        fixture.state.clone(),
        fixture.storage.reference(),
        fixture.storage.database(),
        fixture.storage.startup.0.join("credentials.json"),
        fixture.storage.startup.checkpoint_path(),
    ]
    .into_iter()
    .filter(|path| path.exists())
    .map(|path| {
        let before = identity(&path);
        (path, before)
    })
    .collect();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--retire-startup-snapshot")
        .arg(&source.path)
        .arg(&source.hash)
        .arg(hex(&STORAGE_DEPLOYMENT))
        .arg(&replacement.path)
        .arg(&replacement.hash)
        .arg(&obsolete.path)
        .arg(&obsolete.hash)
        .arg(&fixture.state)
        .arg(fixture.storage.startup.0.join("credentials.json"))
        .arg(fixture.storage.startup.checkpoint_path());
    command = provider_fixture::command(command);
    command.stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let mut input = owner.take_stdin().unwrap();
    let mut response = Zeroizing::new(Vec::from(
        provider_response(
            4,
            1,
            &STORAGE_DEPLOYMENT,
            &source.hash,
            &fixture.wrapping_key,
        )
        .as_slice(),
    ));
    response.extend_from_slice(recovery_root);
    let deadline = Instant::now() + Duration::from_secs(5);
    let challenge = provider_fixture::challenge(&mut owner, &mut 0, deadline);
    let response = challenge
        .as_deref()
        .map(|challenge| provider_fixture::sign(&response, challenge));
    if let Some(response) = response
        && let Err(error) = input.write_all(&response)
    {
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
    drop(input);
    let (mut output, timed_out) = owner.finish_at(deadline).unwrap();
    provider_fixture::remove_challenge(&mut output, challenge.as_deref());
    assert!(!timed_out);
    if let Some(error) = expected_error {
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, format!("{error}\n").as_bytes());
    } else {
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        assert_eq!(
            output.stdout,
            format!(
                "startup_snapshot_retired {} {}\n",
                obsolete.hash, replacement.hash
            )
            .as_bytes()
        );
        assert!(!obsolete.path.exists());
    }
    for (path, original) in &before {
        if expected_error.is_none() && *path == obsolete.path {
            continue;
        }
        assert_eq!(&identity(path), original);
    }
    for bytes in [&output.stdout, &output.stderr] {
        assert_no_secrets(
            bytes,
            &[
                &fixture.storage.root,
                &fixture.authorization_key,
                &fixture.wrapping_key,
                recovery_root,
            ],
        );
    }
}

#[test]
fn a_lost_recovery_root_is_replaced_and_its_selected_snapshot_retired_before_real_storage_recovery()
{
    let mut fixture = ProtectedFixture::new();
    for directory in [
        "old-recovery",
        "new-recovery",
        "different-startup",
        "different-recovery",
        "rewrapped-recovery",
        "restored",
    ] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(fixture.storage.startup.0.join(directory))
            .unwrap();
    }
    let source = fixture.seal(
        "protected/startup.enc",
        Some((&fixture.storage.reference_hash, &fixture.storage.root)),
    );
    let mut old_root = Zeroizing::new([0; 32]);
    let mut new_root = Zeroizing::new([0; 32]);
    let mut restored_wrap = Zeroizing::new([0; 32]);
    let mut rewrapped_root = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(old_root.as_mut()).unwrap();
    SystemRandom::new().fill(new_root.as_mut()).unwrap();
    SystemRandom::new().fill(restored_wrap.as_mut()).unwrap();
    SystemRandom::new().fill(rewrapped_root.as_mut()).unwrap();
    let obsolete = prepare_recovery(&fixture, &source, "old-recovery/startup.enc", &old_root);
    let obsolete_before = identity(&obsolete.path);
    let mut obsolete_ciphertext = fs::read(&obsolete.path).unwrap();
    old_root.zeroize();
    assert!(old_root.iter().all(|byte| *byte == 0));
    let replacement = prepare_recovery(&fixture, &source, "new-recovery/startup.enc", &new_root);
    let replacement_before = identity(&replacement.path);
    let database_before = identity(&fixture.storage.database()).sha256;

    let mut incorrect_root = Zeroizing::new(*new_root);
    incorrect_root[0] ^= 1;
    retire(
        &fixture,
        &source,
        &replacement,
        &obsolete,
        &incorrect_root,
        Some("startup_credentials_integrity"),
    );
    let mut incorrect_hash = replacement.hash.clone();
    incorrect_hash.replace_range(
        ..1,
        if incorrect_hash.starts_with('a') {
            "b"
        } else {
            "a"
        },
    );
    let incorrect = ProtectedSnapshot {
        path: replacement.path.clone(),
        hash: incorrect_hash,
    };
    retire(
        &fixture,
        &source,
        &incorrect,
        &obsolete,
        &new_root,
        Some("startup_credentials_mismatch"),
    );
    fixture.storage.startup.write(
        "old-recovery/startup.enc",
        "a".repeat(608).as_bytes(),
        0o600,
    );
    retire(
        &fixture,
        &source,
        &replacement,
        &obsolete,
        &new_root,
        Some("startup_credentials_mismatch"),
    );
    assert_ne!(identity(&obsolete.path).sha256, obsolete_before.sha256);
    fixture
        .storage
        .startup
        .write("old-recovery/startup.enc", &obsolete_ciphertext, 0o600);
    obsolete_ciphertext.zeroize();
    assert_eq!(identity(&obsolete.path).sha256, obsolete_before.sha256);

    // A valid independent recovery copy for a different payload cannot justify
    // deleting the selected old copy, even under the correct replacement root.
    let different_source = fixture.seal("different-startup/startup.enc", None);
    let different_recovery = prepare_recovery(
        &fixture,
        &different_source,
        "different-recovery/startup.enc",
        &new_root,
    );
    retire(
        &fixture,
        &source,
        &different_recovery,
        &obsolete,
        &new_root,
        Some("startup_credentials_transition_invalid"),
    );
    let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
        .expect("recovery retirement requires the real worker");
    let worker = Path::new(&worker);
    assert!(worker.is_file());
    let command = fixture.command(&source, &fixture.storage.reference(), None, worker);
    let mut controller = ProtectedController::start(&mut fixture, command);
    assert_eq!(controller.status()["application"]["state"], "installed");
    retire(
        &*controller.fixture,
        &source,
        &replacement,
        &obsolete,
        &new_root,
        Some("authorization_state_busy"),
    );
    let original_output = controller.finish();
    assert_eq!(
        identity(&fixture.storage.database()).sha256,
        database_before
    );
    for bytes in [&original_output.stdout, &original_output.stderr] {
        assert_no_secrets(bytes, &[&fixture.wrapping_key, &new_root]);
    }
    retire(&fixture, &source, &replacement, &obsolete, &new_root, None);
    assert!(!obsolete.path.exists());
    assert_eq!(identity(&replacement.path), replacement_before);
    retire(&fixture, &source, &replacement, &obsolete, &new_root, None);

    // A missing old name never bypasses replacement authentication. Missing
    // both copies explicitly rejects; only the independently selected bytes
    // are restored before the same-input confirmation is attempted again.
    let replacement_ciphertext = fs::read(&replacement.path).unwrap();
    fs::remove_file(&replacement.path).unwrap();
    retire(
        &fixture,
        &source,
        &replacement,
        &obsolete,
        &new_root,
        Some("startup_credentials_unavailable"),
    );
    assert!(!replacement.path.exists());
    fixture
        .storage
        .startup
        .write("new-recovery/startup.enc", &replacement_ciphertext, 0o600);
    retire(&fixture, &source, &replacement, &obsolete, &new_root, None);
    // The explicit restore above creates a new file identity. Preserve that
    // confirmed fallback as the baseline for the following transfers.
    let fallback_before = identity(&replacement.path);

    fs::remove_file(&source.path).unwrap();
    fs::remove_file(&different_source.path).unwrap();
    fs::remove_file(&different_recovery.path).unwrap();
    fixture.wrapping_key.zeroize();
    fixture.authorization_key.zeroize();
    fixture.storage.root.zeroize();
    assert!(fixture.wrapping_key.iter().all(|byte| *byte == 0));
    assert!(fixture.authorization_key.iter().all(|byte| *byte == 0));
    assert!(fixture.storage.root.iter().all(|byte| *byte == 0));
    // Neither the normal source nor the primary Recovery remains available.
    // Only this independently retained fallback can establish a replacement
    // Recovery; a wrong fallback root must not leave a destination behind.
    let rewrapped_path = fixture
        .storage
        .startup
        .0
        .join("rewrapped-recovery/startup.enc");
    let refused = fixture.transfer_cli(
        "--rewrap-startup-recovery",
        &replacement,
        &rewrapped_path,
        &incorrect_root,
        &rewrapped_root,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(refused.stderr, b"startup_credentials_integrity\n");
    assert!(!rewrapped_path.exists());
    assert_eq!(identity(&replacement.path), fallback_before);
    let rewrapped_output = fixture.transfer_cli(
        "--rewrap-startup-recovery",
        &replacement,
        &rewrapped_path,
        &new_root,
        &rewrapped_root,
    );
    assert_eq!(rewrapped_output.status.code(), Some(0));
    assert!(rewrapped_output.stderr.is_empty());
    let rewrapped = ProtectedSnapshot {
        hash: identity(&rewrapped_path).sha256,
        path: rewrapped_path,
    };
    let rewrapped_before = identity(&rewrapped.path);
    assert_eq!(
        rewrapped_output.stdout,
        format!("startup_recovery_rewrapped {}\n", rewrapped.hash).as_bytes()
    );
    assert_eq!(identity(&replacement.path), fallback_before);
    assert!(!source.path.exists());
    assert!(!obsolete.path.exists());
    assert_eq!(
        identity(&fixture.storage.database()).sha256,
        database_before
    );
    let restored_path = fixture.storage.startup.0.join("restored/startup.enc");
    let recovered = fixture.transfer_cli(
        "--recover-startup-credentials",
        &rewrapped,
        &restored_path,
        &rewrapped_root,
        &restored_wrap,
    );
    assert_eq!(recovered.status.code(), Some(0));
    assert!(recovered.stderr.is_empty());
    let restored = ProtectedSnapshot {
        hash: identity(&restored_path).sha256,
        path: restored_path,
    };
    assert_eq!(
        recovered.stdout,
        format!("startup_credentials_recovered {}\n", restored.hash).as_bytes()
    );
    fixture.wrapping_key.copy_from_slice(restored_wrap.as_ref());
    let command = fixture.command(&restored, &fixture.storage.reference(), None, worker);
    let mut controller = ProtectedController::start(&mut fixture, command);
    let installed = controller.status();
    assert_eq!(installed["application"]["state"], "installed");
    controller.command("start app", "control_rejected permission_denied");
    controller.source("open storage", true, "control_ok");
    assert_eq!(controller.status(), installed);
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    controller.persist("lock authorization", false);
    controller.persist("unlock authorization", false);
    controller.source("unlock storage", true, "control_ok");
    controller.command("start app", "control_rejected permission_denied");
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    let recovered_output = controller.finish();
    assert_eq!(
        identity(&fixture.storage.database()).sha256,
        database_before
    );
    assert!(!source.path.exists());
    assert!(!obsolete.path.exists());
    assert_eq!(identity(&replacement.path), fallback_before);
    assert_eq!(identity(&rewrapped.path), rewrapped_before);
    for bytes in [&recovered_output.stdout, &recovered_output.stderr] {
        assert_no_secrets(bytes, &[&fixture.wrapping_key, &new_root, &rewrapped_root]);
    }
    // Once newer administrator choices are committed, the recovered source
    // carries an obsolete expectation and cannot authorize even an absent-old
    // retirement confirmation under the same recovery root.
    retire(
        &fixture,
        &restored,
        &replacement,
        &obsolete,
        &new_root,
        Some("authorization_state_mismatch"),
    );

    let wrapping = AuthorizationKey::new(Zeroizing::new(*fixture.wrapping_key));
    let (_, _, _, _, unlock) = StartupCredentials::load(
        &restored.path,
        &restored.hash,
        &hex(&STORAGE_DEPLOYMENT),
        &wrapping,
    )
    .unwrap()
    .into_parts();
    let unlock = unlock.unwrap();
    let reference = StorageReference::load(
        &fixture.storage.reference(),
        &fixture.storage.reference_hash,
        &fixture.storage.manifest.name,
    )
    .unwrap();
    let mut host = fixture.storage.host(false);
    let mut store = Store::open(
        &fixture.storage.database(),
        reference.unseal_credentials(&unlock, &wrapping).unwrap(),
        fixture.storage.context.clone(),
        &host,
    )
    .unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(2),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("permission_denied")
    );
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        host.decide(
            &fixture.storage.manifest.name,
            capability,
            Consent::Allow,
            Duration::from_secs(30),
        )
        .unwrap();
    }
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 2);
    assert!(record.value.as_slice() == UPDATED);
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(1),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("storage_revision_conflict")
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(2),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(3)
    );
    store.close().unwrap();
    drop(store);
    let mut store = Store::open(
        &fixture.storage.database(),
        reference.unseal_credentials(&unlock, &wrapping).unwrap(),
        fixture.storage.context.clone(),
        &host,
    )
    .unwrap();
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 3);
    assert!(record.value.as_slice() == COPY_UPDATED);
    store.close().unwrap();
    drop(store);
    assert_encrypted_database(
        fixture.storage.database().parent().unwrap(),
        &fixture.storage.manifest.name,
        &[&fixture.wrapping_key, &new_root, &rewrapped_root],
    );
}
