//! Restore only the independently retained encrypted file set after the old
//! deployment and normal roots are gone. TLS and admitted code are redeployed.
//! This state has never rotated, so there are no prior segment archives. A
//! rotated deployment must also retain all archives required by its policy.

use super::*;

pub(super) const BACKUP_FILES: [&str; 6] = [
    "credentials.json",
    "checkpoint/current.json",
    "authorization/current.enc",
    "copy-custody/reference.json",
    "copy-database/records.db",
    "recovery/startup.enc",
];

pub(super) fn retained_files(directory: &Path) -> Vec<(PathBuf, Identity)> {
    BACKUP_FILES
        .into_iter()
        .map(|name| directory.join(name))
        .filter(|path| path.exists())
        .map(|path| {
            let before = identity(&path);
            (path, before)
        })
        .collect()
}

pub(super) fn assert_retained(files: &[(PathBuf, Identity)]) {
    for (path, before) in files {
        assert_eq!(&identity(path), before);
    }
}

pub(super) fn retain_file(source: &Path, destination: &Path) {
    let metadata = fs::symlink_metadata(source).unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.nlink(), 1);
    assert_eq!(metadata.mode() & 0o777, 0o600);
    let mut input = fs::File::open(source).unwrap();
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(destination)
        .unwrap();
    assert_eq!(io::copy(&mut input, &mut output).unwrap(), metadata.len());
    output.sync_all().unwrap();
    fs::File::open(destination.parent().unwrap())
        .unwrap()
        .sync_all()
        .unwrap();
    assert_eq!(identity(source).sha256, identity(destination).sha256);
}

fn refuse_reconstruction(
    fixture: &ProtectedFixture,
    snapshot: &ProtectedSnapshot,
    reference: &Path,
    worker: &Path,
    authenticate: bool,
    expected: &str,
) {
    let before = retained_files(&fixture.storage.startup.0);
    let startup_before = identity(&snapshot.path);
    let mut command = fixture.command(snapshot, reference, None, worker);
    let arguments: Vec<_> = command.get_args().map(OsStr::to_os_string).collect();
    let response = provider_input(&arguments, fixture.wrapping_key.as_slice());
    command = provider_fixture::command(command);
    command.stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let mut input = owner.take_stdin().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut offset = 0;
    assert_eq!(
        owner
            .stdout_line_after(&mut offset, deadline)
            .unwrap()
            .unwrap(),
        b"startup_provider_required\n"
    );
    let challenge = owner
        .stdout_line_after(&mut offset, deadline)
        .unwrap()
        .unwrap();
    input
        .write_all(&provider_fixture::sign(&response, &challenge))
        .unwrap();
    if authenticate {
        let challenge = owner
            .stdout_line_after(&mut offset, deadline)
            .unwrap()
            .unwrap();
        let request = fixture_challenge(&fixture.storage.startup, &challenge).unwrap();
        let proof =
            ekdys_server::authorization::control::sign_control(&ADMINISTRATOR_SEED, &request)
                .unwrap();
        writeln!(input, "authenticate {}", proof.signature).unwrap();
    }
    drop(input);
    let (output, timed_out) = owner.finish_at(deadline).unwrap();
    assert!(!timed_out);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stderr, format!("{expected}\n").as_bytes());
    assert!(
        !std::str::from_utf8(&output.stdout)
            .unwrap()
            .contains("ready localhost:")
    );
    assert_retained(&before);
    assert_eq!(identity(&snapshot.path), startup_before);
    for bytes in [&output.stdout, &output.stderr] {
        assert_no_secrets(bytes, &[&fixture.wrapping_key]);
    }
}

fn verify_recovery_receipt(
    fixture: &ProtectedFixture,
    recovery: &ProtectedSnapshot,
    recovery_root: &[u8; 32],
) -> [u8; 32] {
    let before = retained_files(&fixture.storage.startup.0);
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--verify-startup-recovery")
        .arg("--startup-provider")
        .arg(provider_fixture::public_key())
        .arg(&recovery.path)
        .arg(&recovery.hash)
        .arg(hex(&STORAGE_DEPLOYMENT))
        .stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let mut input = owner.take_stdin().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let challenge = provider_fixture::challenge(&mut owner, &mut 0, deadline).unwrap();
    let request = provider_fixture::request(&challenge);
    assert_eq!(request[8], 5);
    assert_eq!(hex(&request[16..48]), recovery.hash);
    assert_eq!(
        &request[48..80],
        digest(&SHA256, &STORAGE_DEPLOYMENT).as_ref()
    );
    let template = provider_response(5, 1, &STORAGE_DEPLOYMENT, &recovery.hash, recovery_root);
    let response = provider_fixture::sign(template.as_ref(), &challenge);
    assert_eq!(response.len(), 192);
    input.write_all(&response).unwrap();
    drop(input);
    drop(response);
    let (mut output, timed_out) = owner.finish_at(deadline).unwrap();
    provider_fixture::remove_challenge(&mut output, Some(&challenge));
    assert!(!timed_out);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(
        output.stdout,
        format!("startup_recovery_verified {}\n", recovery.hash).as_bytes()
    );
    assert_retained(&before);
    for bytes in [&output.stdout, &output.stderr] {
        assert_no_secrets(bytes, &[recovery_root]);
    }
    provider_fixture::nonce(&challenge)
}

#[test]
fn encrypted_backup_rebuilds_a_new_deployment_after_the_original_files_and_normal_roots_are_gone() {
    let mut fixture = ProtectedFixture::new();
    let mut target = CopyTarget::new(&fixture.storage);
    let snapshot = fixture.seal(
        "protected/startup.enc",
        Some((&fixture.storage.reference_hash, &fixture.storage.root)),
    );
    let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
        .expect("backup reconstruction requires the real worker");
    let worker = Path::new(&worker);
    assert!(worker.is_file());
    let original_database = identity(&fixture.storage.database());
    let command = fixture.command(
        &snapshot,
        &fixture.storage.reference(),
        Some(&target),
        worker,
    );
    let mut controller = ProtectedController::start(&mut fixture, command);
    controller.source("open storage", true, "control_ok");
    controller.supply(
        "backup storage",
        &target.root,
        false,
        "control_rejected plugin_disabled",
    );
    assert!(!target.database.exists());
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.supply(
        "backup storage",
        &target.root,
        false,
        "control_rejected permission_denied",
    );
    assert!(!target.database.exists());
    controller.persist("approve storage read", true);
    controller.supply(
        "backup storage",
        &target.root,
        false,
        "control_rejected permission_denied",
    );
    assert!(!target.database.exists());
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
    let backup_database = identity(&target.database);
    assert_eq!(fields[1], backup_database.sha256);
    assert_eq!(fields[2].parse::<u64>().unwrap(), backup_database.bytes);
    assert_eq!(
        fs::read_dir(target.database.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>(),
        [OsString::from("records.db")]
    );
    controller.supply(
        "backup storage",
        &target.root,
        false,
        "control_rejected storage_exists",
    );
    assert_eq!(identity(&target.database), backup_database);
    let original_output = controller.finish();
    assert_eq!(
        identity(&fixture.storage.database()).sha256,
        original_database.sha256
    );
    for bytes in [&original_output.stdout, &original_output.stderr] {
        fixture.assert_no_secrets(bytes, &target);
    }

    for directory in ["selected", "recovery"] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(fixture.storage.startup.0.join(directory))
            .unwrap();
    }
    let selected = fixture.update_cli(&snapshot, "selected/startup.enc");
    let backup_selected =
        fixture.update_storage_cli(&selected, "target-protected/startup.enc", &target);
    let mut recovery_key = Zeroizing::new([0; 32]);
    let mut replacement_key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(recovery_key.as_mut()).unwrap();
    SystemRandom::new().fill(replacement_key.as_mut()).unwrap();
    let recovery_path = fixture.storage.startup.0.join("recovery/startup.enc");
    let prepared = fixture.transfer_cli(
        "--prepare-startup-recovery",
        &backup_selected,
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
    let backup_set = retained_files(&fixture.storage.startup.0);
    assert_eq!(backup_set.len(), BACKUP_FILES.len());
    for (path, _) in &backup_set {
        fixture.assert_no_secrets(&fs::read(path).unwrap(), &target);
        assert_no_secrets(&fs::read(path).unwrap(), &[&recovery_key]);
    }
    assert_eq!(identity(&target.database), backup_database);

    // The recovery set deliberately contains no normal startup snapshot,
    // source database, TLS private key, raw root, grant, worker or executable.
    // A replacement TLS identity and the admitted package are provisioned here.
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
    ] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(rebuilt.0.join(directory))
            .unwrap();
    }
    for relative in BACKUP_FILES {
        retain_file(
            &fixture.storage.startup.0.join(relative),
            &rebuilt.0.join(relative),
        );
    }
    let original_path = fixture.storage.startup.0.clone();
    let original = std::mem::replace(&mut fixture.storage.startup, rebuilt);
    drop(original);
    assert!(!original_path.exists());
    assert!(!snapshot.path.exists());
    assert!(!selected.path.exists());
    assert!(!backup_selected.path.exists());
    assert!(!target.database.exists());
    fixture.storage.root.zeroize();
    fixture.authorization_key.zeroize();
    fixture.wrapping_key.zeroize();
    target.root.zeroize();
    assert!(fixture.storage.root.iter().all(|byte| *byte == 0));
    assert!(fixture.authorization_key.iter().all(|byte| *byte == 0));
    assert!(fixture.wrapping_key.iter().all(|byte| *byte == 0));
    assert!(target.root.iter().all(|byte| *byte == 0));
    fixture.state = fixture.storage.startup.0.join("authorization/current.enc");
    let reference_path = fixture
        .storage
        .startup
        .0
        .join("copy-custody/reference.json");
    let database_path = fixture.storage.startup.0.join("copy-database/records.db");
    let recovery = ProtectedSnapshot {
        path: fixture.storage.startup.0.join("recovery/startup.enc"),
        hash: recovery_hash,
    };
    let restored_path = fixture.storage.startup.0.join("restored/startup.enc");
    let before = retained_files(&fixture.storage.startup.0);
    // The receiving owner verifies only its independently retained Recovery
    // selection after the original deployment and normal roots are gone. This
    // authenticates the backup without creating a normal startup snapshot.
    let first_nonce = verify_recovery_receipt(&fixture, &recovery, &recovery_key);
    assert!(!restored_path.exists());
    let second_nonce = verify_recovery_receipt(&fixture, &recovery, &recovery_key);
    assert_ne!(first_nonce, second_nonce);
    assert!(!restored_path.exists());
    assert_eq!(
        fs::read_dir(restored_path.parent().unwrap())
            .unwrap()
            .count(),
        0
    );
    assert_retained(&before);
    let mut wrong_recovery = Zeroizing::new(*recovery_key);
    wrong_recovery[0] ^= 1;
    let refused = fixture.transfer_cli(
        "--recover-startup-credentials",
        &recovery,
        &restored_path,
        &wrong_recovery,
        &replacement_key,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(refused.stderr, b"startup_credentials_integrity\n");
    assert!(!restored_path.exists());
    assert_retained(&before);
    let mut wrong_pin = recovery.hash.clone();
    wrong_pin.replace_range(..1, if wrong_pin.starts_with('a') { "b" } else { "a" });
    let wrong_snapshot = ProtectedSnapshot {
        path: recovery.path.clone(),
        hash: wrong_pin,
    };
    let refused = fixture.transfer_cli(
        "--recover-startup-credentials",
        &wrong_snapshot,
        &restored_path,
        &recovery_key,
        &replacement_key,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(refused.stderr, b"startup_credentials_mismatch\n");
    assert!(!restored_path.exists());
    assert_retained(&before);
    let recovered = fixture.transfer_cli(
        "--recover-startup-credentials",
        &recovery,
        &restored_path,
        &recovery_key,
        &replacement_key,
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
    assert_retained(&before);
    fixture
        .wrapping_key
        .copy_from_slice(replacement_key.as_ref());

    // Every indispensable component is independently rejected while missing.
    // Restoring one file does not substitute a new hash or infer new authority.
    for (relative, authenticate, error) in [
        ("credentials.json", false, "file_unavailable"),
        (
            "checkpoint/current.json",
            false,
            "credential_checkpoint_unavailable",
        ),
        (
            "authorization/current.enc",
            false,
            "authorization_state_unavailable",
        ),
        (
            "copy-custody/reference.json",
            true,
            "storage_reference_unavailable",
        ),
    ] {
        let path = fixture.storage.startup.0.join(relative);
        let ciphertext = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        refuse_reconstruction(
            &fixture,
            &restored,
            &reference_path,
            worker,
            authenticate,
            error,
        );
        assert!(!path.exists());
        fixture.storage.startup.write(relative, &ciphertext, 0o600);
    }
    for (relative, authenticate, error) in [
        (
            "checkpoint/current.json",
            false,
            "invalid_credential_checkpoint",
        ),
        (
            "authorization/current.enc",
            false,
            "authorization_state_mismatch",
        ),
        (
            "copy-custody/reference.json",
            true,
            "storage_reference_mismatch",
        ),
    ] {
        let path = fixture.storage.startup.0.join(relative);
        let ciphertext = fs::read(&path).unwrap();
        let mut changed = ciphertext.clone();
        if relative.starts_with("checkpoint") {
            changed = b"{}".to_vec();
        } else {
            changed[0] = if changed[0] == b'a' { b'b' } else { b'a' };
        }
        fixture.storage.startup.write(relative, &changed, 0o600);
        refuse_reconstruction(
            &fixture,
            &restored,
            &reference_path,
            worker,
            authenticate,
            error,
        );
        fixture.storage.startup.write(relative, &ciphertext, 0o600);
    }
    assert_eq!(identity(&database_path).sha256, backup_database.sha256);
    let command = fixture.command(&restored, &reference_path, None, worker);
    let mut controller = ProtectedController::start(&mut fixture, command);
    let installed = controller.status();
    assert_eq!(installed["application"]["state"], "installed");
    controller.command("start app", "control_rejected permission_denied");
    let database_bytes = fs::read(&database_path).unwrap();
    fs::remove_file(&database_path).unwrap();
    controller.source("open storage", true, "control_rejected storage_unavailable");
    assert!(!database_path.exists());
    assert_eq!(controller.status(), installed);
    controller
        .fixture
        .storage
        .startup
        .write("copy-database/records.db", &database_bytes, 0o600);
    let mut damaged = database_bytes.clone();
    damaged[0] ^= 1;
    controller
        .fixture
        .storage
        .startup
        .write("copy-database/records.db", &damaged, 0o600);
    let damaged_before = identity(&database_path);
    controller.source(
        "open storage",
        true,
        "control_rejected storage_integrity_failed",
    );
    assert_eq!(identity(&database_path), damaged_before);
    assert_eq!(controller.status(), installed);
    controller
        .fixture
        .storage
        .startup
        .write("copy-database/records.db", &database_bytes, 0o600);
    controller.source("open storage", true, "control_ok");
    assert_eq!(controller.status(), installed);
    controller.command("start app", "control_rejected permission_denied");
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
    assert_eq!(identity(&database_path).sha256, backup_database.sha256);
    for bytes in [&recovered_output.stdout, &recovered_output.stderr] {
        assert_no_secrets(bytes, &[&fixture.wrapping_key, &recovery_key]);
    }

    // The independently restored envelope supplies the opaque DEK to a fresh
    // Rust owner; persisted Allow is still insufficient to read or write.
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
    assert_eq!(
        reference.database_path(),
        database_path.canonicalize().unwrap()
    );
    let mut host = fixture.storage.host(false);
    let mut store = Store::open(
        &database_path,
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
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(2),
                ORIGINAL,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("storage_revision_conflict")
    );
    store.close().unwrap();
    drop(store);
    let mut store = Store::open(
        &database_path,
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
        database_path.parent().unwrap(),
        &fixture.storage.manifest.name,
        &[&fixture.wrapping_key, &recovery_key],
    );
    assert_eq!(identity(&recovery.path).sha256, recovery.hash);
    assert!(!original_path.exists());
}
