//! Retain and reauthenticate two genuine encrypted history segments together
//! with the standalone SQLCipher backup, without making startup replay them.

use super::backup::{BACKUP_FILES, assert_retained, retain_file, retained_files};
use super::*;
use ekdys_server::authorization::state::{MAX_HISTORY_ENTRIES, PermissionKey};

const ARCHIVES: [&str; 2] = ["archives/first.enc", "archives/second.enc"];

fn rotate_history_twice(fixture: &mut ProtectedFixture) {
    let configuration =
        fs::read_to_string(fixture.storage.startup.0.join("credentials.json")).unwrap();
    let trust = BootstrapTrust::from_hex(
        fixture.storage.startup.trusted_key(),
        fixture.storage.startup.configuration_hash(),
    )
    .unwrap();
    let binding = BootstrapConfiguration::from_json(&configuration, &trust)
        .unwrap()
        .authorization_state_binding()
        .unwrap();
    let package =
        ekdys_package::Package::read(&fixture.storage.startup.0.join("application")).unwrap();
    let app = PermissionKey::for_package(&package, Capability::AppHandle).unwrap();
    let read = PermissionKey::for_package(&package, Capability::StorageRead).unwrap();
    let write = PermissionKey::for_package(&package, Capability::StorageWrite).unwrap();
    let key = AuthorizationKey::new(Zeroizing::new(*fixture.authorization_key));
    let mut owner =
        AuthorizationStateStore::load(&fixture.state, &fixture.state_hash, &key, &binding).unwrap();
    for (segment, archive) in ARCHIVES.into_iter().enumerate() {
        for index in owner.state().history().len()..MAX_HISTORY_ENTRIES {
            let candidate = match index % 6 {
                0 => owner.prepare_permission(read, true, &key),
                1 => owner.prepare_permission(write, false, &key),
                2 => owner.prepare(true, &key),
                3 => owner.prepare_permission(app, false, &key),
                4 => owner.prepare_permission(read, false, &key),
                _ => owner.prepare(false, &key),
            }
            .unwrap();
            owner.commit(&candidate, &key).unwrap();
        }
        let old_hash = owner.expected_hash();
        let archive = fixture.storage.startup.0.join(archive);
        let candidate = owner.prepare_rotation(&key, &archive).unwrap();
        // This external fixture durably retains each exact encrypted proposal
        // before acknowledging the explicit rotation to the state owner.
        let retained = fixture
            .storage
            .startup
            .0
            .join("rotation-candidates")
            .join(format!("{}.enc", segment + 1));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(retained)
            .unwrap();
        file.write_all(candidate.ciphertext().as_bytes()).unwrap();
        file.sync_all().unwrap();
        fs::File::open(fixture.storage.startup.0.join("rotation-candidates"))
            .unwrap()
            .sync_all()
            .unwrap();
        let revision = 1 + (segment as u64 + 1) * MAX_HISTORY_ENTRIES as u64;
        assert_eq!(candidate.revision(), revision);
        assert_eq!(identity(&archive).sha256, old_hash);
        drop(owner);
        owner = AuthorizationStateStore::commit_rotation(
            &fixture.state,
            &old_hash,
            candidate.hash(),
            candidate.ciphertext(),
            &key,
            &binding,
            &archive,
        )
        .unwrap();
        assert_eq!(owner.state().revision(), revision);
        assert!(owner.state().history().is_empty());
        assert_eq!(owner.state().previous_segment_hash(), old_hash);
        assert!(owner.state().decision(read) == Some(true));
        assert!(owner.state().decision(write) == Some(false));
        assert!(owner.state().decision(app) == Some(false));
    }
    let unlocked = owner.prepare(false, &key).unwrap();
    owner.commit(&unlocked, &key).unwrap();
    assert!(!owner.state().locked());
    fixture.state_revision = owner.state().revision();
    fixture.state_hash = owner.expected_hash();
}

fn history_arguments(
    fixture: &ProtectedFixture,
    snapshot: &ProtectedSnapshot,
    archives: &[PathBuf],
) -> Vec<OsString> {
    let mut arguments = vec![
        "--verify-authorization-history".into(),
        "--startup-credentials".into(),
        snapshot.path.as_os_str().to_owned(),
        snapshot.hash.clone().into(),
        hex(&STORAGE_DEPLOYMENT).into(),
        fixture.state.as_os_str().to_owned(),
        fixture
            .storage
            .startup
            .0
            .join("credentials.json")
            .into_os_string(),
        fixture.storage.startup.checkpoint_path().into_os_string(),
    ];
    arguments.extend(archives.iter().map(|path| path.as_os_str().to_owned()));
    arguments
}

fn verify_history(
    fixture: &ProtectedFixture,
    snapshot: &ProtectedSnapshot,
    archives: &[PathBuf],
    error: Option<&str>,
) {
    let mut protected = retained_files(&fixture.storage.startup.0);
    protected.push((snapshot.path.clone(), identity(&snapshot.path)));
    for relative in ARCHIVES {
        let path = fixture.storage.startup.0.join(relative);
        if path.exists() {
            protected.push((path.clone(), identity(&path)));
        }
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command.args(history_arguments(fixture, snapshot, archives));
    command = provider_fixture::command(command);
    command.stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let mut input = owner.take_stdin().unwrap();
    let response = provider_response(
        4,
        1,
        &STORAGE_DEPLOYMENT,
        &snapshot.hash,
        &fixture.wrapping_key,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let challenge = provider_fixture::challenge(&mut owner, &mut 0, deadline);
    let response = challenge
        .as_deref()
        .map(|challenge| provider_fixture::sign(&response[..], challenge));
    if let Some(response) = response
        && let Err(error) = input.write_all(&response)
    {
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
    drop(input);
    let (mut output, timed_out) = owner.finish_at(deadline).unwrap();
    provider_fixture::remove_challenge(&mut output, challenge.as_deref());
    assert!(!timed_out);
    if let Some(error) = error {
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, format!("{error}\n").as_bytes());
    } else {
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        assert_eq!(
            output.stdout,
            format!(
                "authorization_history_verified {} 2 {} {}\n",
                fixture.state_revision,
                fixture.state_revision - 1,
                fixture.state_hash,
            )
            .as_bytes()
        );
    }
    for bytes in [&output.stdout, &output.stderr] {
        assert_no_secrets(bytes, &[&fixture.wrapping_key]);
    }
    assert_retained(&protected);
}

#[test]
fn two_rotated_history_segments_survive_full_backup_and_independent_new_directory_recovery() {
    let mut fixture = ProtectedFixture::new();
    for directory in ["archives", "rotation-candidates", "selected", "recovery"] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(fixture.storage.startup.0.join(directory))
            .unwrap();
    }
    rotate_history_twice(&mut fixture);
    let mut target = CopyTarget::new(&fixture.storage);
    let snapshot = fixture.seal(
        "protected/startup.enc",
        Some((&fixture.storage.reference_hash, &fixture.storage.root)),
    );
    let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
        .expect("history recovery requires the real worker");
    let worker = Path::new(&worker);
    assert!(worker.is_file());
    let command = fixture.command(
        &snapshot,
        &fixture.storage.reference(),
        Some(&target),
        worker,
    );
    let mut controller = ProtectedController::start(&mut fixture, command);
    controller.source("open storage", true, "control_ok");
    controller.command("start app", "control_rejected permission_denied");
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    controller.write("backup storage");
    controller.expect("storage_root_required");
    controller
        .input
        .as_mut()
        .unwrap()
        .write_all(target.root.as_ref())
        .unwrap();
    let receipt = controller.line();
    let fields: Vec<_> = receipt.split(' ').collect();
    assert_eq!(fields.len(), 3);
    assert_eq!(fields[0], "storage_backup_ready");
    let database_receipt = identity(&target.database);
    assert_eq!(fields[1], database_receipt.sha256);
    assert_eq!(fields[2].parse::<u64>().unwrap(), database_receipt.bytes);
    assert_eq!(
        fs::read_dir(target.database.parent().unwrap())
            .unwrap()
            .count(),
        1
    );
    let original_output = controller.finish();
    for bytes in [&original_output.stdout, &original_output.stderr] {
        fixture.assert_no_secrets(bytes, &target);
    }
    let selected = fixture.update_cli(&snapshot, "selected/startup.enc");
    let selected_backup =
        fixture.update_storage_cli(&selected, "target-protected/startup.enc", &target);
    let mut recovery_key = Zeroizing::new([0; 32]);
    let mut new_wrap = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(recovery_key.as_mut()).unwrap();
    SystemRandom::new().fill(new_wrap.as_mut()).unwrap();
    let recovery_path = fixture.storage.startup.0.join("recovery/startup.enc");
    let prepared = fixture.transfer_cli(
        "--prepare-startup-recovery",
        &selected_backup,
        &recovery_path,
        &fixture.wrapping_key,
        &recovery_key,
    );
    assert_eq!(prepared.status.code(), Some(0));
    assert!(prepared.stderr.is_empty());
    let recovery_hash = identity(&recovery_path).sha256;
    assert_eq!(
        prepared.stdout,
        format!("startup_recovery_prepared {recovery_hash}\n").as_bytes()
    );
    let archive_before: Vec<_> = ARCHIVES
        .into_iter()
        .map(|name| (name, identity(&fixture.storage.startup.0.join(name))))
        .collect();

    let mut rebuilt = StartupDirectory::new();
    rebuilt.1 = fixture.storage.startup.1.clone();
    rebuilt.2 = fixture.storage.startup.2.clone();
    rebuilt.write("application/plugin.json", MANIFEST.as_bytes(), 0o600);
    rebuilt.write("application/plugin.js", SOURCE.as_bytes(), 0o600);
    fs::remove_file(rebuilt.0.join("credentials.json")).unwrap();
    fs::remove_file(rebuilt.checkpoint_path()).unwrap();
    for directory in [
        "authorization",
        "copy-custody",
        "copy-database",
        "recovery",
        "restored",
        "retained-decisions",
        "archives",
    ] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(rebuilt.0.join(directory))
            .unwrap();
    }
    for relative in BACKUP_FILES.into_iter().chain(ARCHIVES) {
        retain_file(
            &fixture.storage.startup.0.join(relative),
            &rebuilt.0.join(relative),
        );
        fixture.assert_no_secrets(&fs::read(rebuilt.0.join(relative)).unwrap(), &target);
    }
    let original_path = fixture.storage.startup.0.clone();
    let original = std::mem::replace(&mut fixture.storage.startup, rebuilt);
    drop(original);
    assert!(!original_path.exists());
    assert!(!snapshot.path.exists());
    assert!(!selected_backup.path.exists());
    fixture.storage.root.zeroize();
    fixture.authorization_key.zeroize();
    fixture.wrapping_key.zeroize();
    target.root.zeroize();
    assert!(fixture.storage.root.iter().all(|byte| *byte == 0));
    assert!(fixture.authorization_key.iter().all(|byte| *byte == 0));
    assert!(fixture.wrapping_key.iter().all(|byte| *byte == 0));
    assert!(target.root.iter().all(|byte| *byte == 0));
    fixture.state = fixture.storage.startup.0.join("authorization/current.enc");
    let recovery = ProtectedSnapshot {
        path: fixture.storage.startup.0.join("recovery/startup.enc"),
        hash: recovery_hash,
    };
    let restored_path = fixture.storage.startup.0.join("restored/startup.enc");
    let recovered = fixture.transfer_cli(
        "--recover-startup-credentials",
        &recovery,
        &restored_path,
        &recovery_key,
        &new_wrap,
    );
    assert_eq!(recovered.status.code(), Some(0));
    assert!(recovered.stderr.is_empty());
    let restored = ProtectedSnapshot {
        path: restored_path.clone(),
        hash: identity(&restored_path).sha256,
    };
    assert_eq!(
        recovered.stdout,
        format!("startup_credentials_recovered {}\n", restored.hash).as_bytes()
    );
    fixture.wrapping_key.copy_from_slice(new_wrap.as_ref());
    let database = fixture.storage.startup.0.join("copy-database/records.db");
    assert_eq!(identity(&database).sha256, database_receipt.sha256);
    assert_eq!(identity(&database).bytes, database_receipt.bytes);
    for (relative, before) in &archive_before {
        assert_eq!(
            identity(&fixture.storage.startup.0.join(relative)).sha256,
            before.sha256
        );
    }
    let oldest = fixture.storage.startup.0.join(ARCHIVES[0]);
    let newest = fixture.storage.startup.0.join(ARCHIVES[1]);
    let ordered = [newest.clone(), oldest.clone()];
    verify_history(&fixture, &restored, &ordered, None);
    verify_history(
        &fixture,
        &restored,
        &[],
        Some("authorization_history_incomplete"),
    );
    verify_history(
        &fixture,
        &restored,
        std::slice::from_ref(&newest),
        Some("authorization_history_incomplete"),
    );
    verify_history(
        &fixture,
        &restored,
        &[oldest.clone(), newest.clone()],
        Some("authorization_state_mismatch"),
    );
    verify_history(
        &fixture,
        &restored,
        &[newest.clone(), newest.clone()],
        Some("authorization_history_invalid_target"),
    );
    let held = newest.with_extension("held");
    fs::rename(&newest, &held).unwrap();
    verify_history(
        &fixture,
        &restored,
        &ordered,
        Some("authorization_archive_unavailable"),
    );
    fs::rename(&held, &newest).unwrap();
    let ciphertext = fs::read(&oldest).unwrap();
    let mut changed = ciphertext.clone();
    changed[0] = if changed[0] == b'a' { b'b' } else { b'a' };
    fixture.storage.startup.write(ARCHIVES[0], &changed, 0o600);
    verify_history(
        &fixture,
        &restored,
        &ordered,
        Some("authorization_state_mismatch"),
    );
    fixture
        .storage
        .startup
        .write(ARCHIVES[0], &ciphertext[..31], 0o600);
    verify_history(
        &fixture,
        &restored,
        &ordered,
        Some("invalid_authorization_state"),
    );
    fixture
        .storage
        .startup
        .write(ARCHIVES[0], &ciphertext, 0o600);
    verify_history(&fixture, &restored, &ordered, None);

    // Current startup only needs its authenticated bounded baseline. History
    // verification is explicit and does not become boot-time archive replay.
    let archives_directory = fixture.storage.startup.0.join("archives");
    let archives_held = fixture.storage.startup.0.join("archives-held");
    fs::rename(&archives_directory, &archives_held).unwrap();
    let reference_path = fixture
        .storage
        .startup
        .0
        .join("copy-custody/reference.json");
    let command = fixture.command(&restored, &reference_path, None, worker);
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
    let output = controller.finish();
    for bytes in [&output.stdout, &output.stderr] {
        assert_no_secrets(bytes, &[&fixture.wrapping_key, &recovery_key]);
    }
    fs::rename(&archives_held, &archives_directory).unwrap();
    assert_eq!(identity(&database).sha256, database_receipt.sha256);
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
        &reference_path,
        &target.reference_hash,
        &fixture.storage.manifest.name,
    )
    .unwrap();
    assert_eq!(reference.database_path(), database.canonicalize().unwrap());
    let mut host = fixture.storage.host(false);
    let mut store = Store::open(
        &database,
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
    assert_eq!(identity(&recovery.path).sha256, recovery.hash);
    for (relative, before) in &archive_before {
        assert_eq!(
            identity(&fixture.storage.startup.0.join(relative)).sha256,
            before.sha256
        );
    }
    assert_encrypted_database(
        database.parent().unwrap(),
        &fixture.storage.manifest.name,
        &[&fixture.wrapping_key, &recovery_key],
    );
    assert!(!original_path.exists());
}
