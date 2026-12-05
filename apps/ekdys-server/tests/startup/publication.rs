use super::*;
use ekdys_server::bootstrap::credentials::MAX_BOOTSTRAP_BYTES;
use std::{
    io::Seek,
    os::unix::fs::{MetadataExt, symlink},
};

#[path = "publication/reconciliation.rs"]
mod reconciliation;

#[path = "publication/checkpoint.rs"]
mod checkpoint;

#[path = "publication/authorization.rs"]
mod authorization;

#[path = "publication/packages.rs"]
mod packages;

struct Policy {
    hash: String,
    envelope: Vec<u8>,
}

fn sign_policy(fixture: &StartupDirectory, payload: &str) -> Policy {
    let mut input = vec![37; 32];
    input.extend_from_slice(payload.as_bytes());
    let (output, timed_out) = run_signer(
        fixture,
        "--sign-bootstrap",
        &input,
        OutputMode::Capture,
        true,
    );
    input.fill(0);
    assert!(!timed_out);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let proof: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(proof["publicKey"].as_str(), Some(fixture.trusted_key()));
    Policy {
        hash: configuration_hash(payload),
        envelope: serde_json::json!({"payload":payload,"signature":proof["signature"]})
            .to_string()
            .into_bytes(),
    }
}

fn publication_command(
    fixture: &StartupDirectory,
    path: &Path,
    old_hash: &str,
    new_hash: &str,
) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--publish-credentials")
        .arg(path)
        .arg(fixture.checkpoint_path())
        .arg(fixture.trusted_key())
        .arg(old_hash)
        .arg(new_hash)
        .env("EKDYS_SERVER_PORT", "invalid-port");
    command
}

fn publish(
    fixture: &StartupDirectory,
    path: &Path,
    old_hash: &str,
    candidate: &Policy,
    stdout: OutputMode,
    close_input: bool,
) -> (Output, bool) {
    let mut command = publication_command(fixture, path, old_hash, &candidate.hash);
    command.stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, stdout, OutputMode::Capture).unwrap();
    let mut input = owner.take_stdin().unwrap();
    let written = input.write_all(&candidate.envelope);
    let live_input = if close_input {
        drop(input);
        None
    } else {
        Some(input)
    };
    let completed = owner.finish(Duration::from_secs(5));
    drop(live_input);
    let result = completed.expect("publication output and direct child cleanup");
    if let Err(error) = written {
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
    assert!(!fixture.0.join("worker-started").try_exists().unwrap());
    result
}

#[track_caller]
fn assert_publication(result: &(Output, bool), code: i32, stdout: &[u8], error: &[u8]) {
    assert!(
        !result.1,
        "publication exceeded its original five-second test budget"
    );
    assert_eq!(
        result.0.status.code(),
        Some(code),
        "publication diagnostic: {:?}",
        String::from_utf8_lossy(&result.0.stderr),
    );
    assert_eq!(result.0.stdout, stdout);
    assert_eq!(result.0.stderr, error);
}

fn file_state(path: &Path) -> (Vec<u8>, u64, i64, i64, u32, u64) {
    let metadata = fs::metadata(path).unwrap();
    (
        fs::read(path).unwrap(),
        metadata.ino(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.mode(),
        metadata.nlink(),
    )
}

fn check_current(fixture: &StartupDirectory, hash: &str, expected: &[u8]) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--check-config")
        .arg(fixture.0.join("certificate.pem"))
        .arg(fixture.0.join("private-key.pem"))
        .arg(fixture.0.join("credentials.json"))
        .arg(fixture.checkpoint_path())
        .arg(fixture.trusted_key())
        .arg(hash)
        .env_remove("EKDYS_SERVER_PORT")
        .stdin(Stdio::piped());
    let mut owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let input = owner.take_stdin().unwrap();
    let result = owner.finish(Duration::from_secs(5)).unwrap();
    drop(input);
    assert_publication(
        &result,
        if expected.is_empty() { 0 } else { 1 },
        if expected.is_empty() {
            b"config_ok\n"
        } else {
            b""
        },
        expected,
    );
}

fn directory_entries(path: &Path) -> Vec<OsString> {
    let mut entries: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    entries.sort();
    entries
}

#[test]
fn signed_publication_rejects_partial_changes_serializes_writers_and_reports_lost_success_as_unknown()
 {
    let fixture = StartupDirectory::new();
    let path = fixture.0.join("credentials.json");
    let original_payload = bootstrap_payload();
    let original = sign_policy(&fixture, &original_payload);
    fixture.write("credentials.json", &original.envelope, 0o600);
    let mut restricted: serde_json::Value = serde_json::from_str(&original_payload).unwrap();
    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    restricted["subjects"].as_array_mut().unwrap().reverse();
    let revoked = sign_policy(&fixture, &restricted.to_string());
    let before = file_state(&path);
    let entries_before = directory_entries(&fixture.0);

    let mut wrong_pin = Policy {
        hash: original.hash.clone(),
        envelope: revoked.envelope.clone(),
    };
    let result = publish(
        &fixture,
        &path,
        &original.hash,
        &wrong_pin,
        OutputMode::Capture,
        true,
    );
    assert_publication(&result, 1, b"", b"bootstrap_configuration_mismatch\n");
    assert_eq!(file_state(&path), before);
    wrong_pin.hash = revoked.hash.clone();
    let result = publish(
        &fixture,
        &path,
        &revoked.hash,
        &wrong_pin,
        OutputMode::Capture,
        true,
    );
    // The independent ready checkpoint rejects an old expectation that does
    // not name its current policy before considering the configuration.
    assert_publication(&result, 1, b"", b"credential_checkpoint_mismatch\n");
    assert_eq!(file_state(&path), before);

    let mut damaged: serde_json::Value = serde_json::from_slice(&revoked.envelope).unwrap();
    let signature = damaged["signature"].as_str().unwrap();
    let first = if signature.starts_with('0') { "1" } else { "0" };
    damaged["signature"] = format!("{first}{}", &signature[1..]).into();
    let damaged = Policy {
        hash: revoked.hash.clone(),
        envelope: damaged.to_string().into_bytes(),
    };
    let result = publish(
        &fixture,
        &path,
        &original.hash,
        &damaged,
        OutputMode::Capture,
        true,
    );
    assert_publication(&result, 1, b"", b"bootstrap_verification_failed\n");
    assert_eq!(file_state(&path), before);

    // Each candidate first requests a valid revocation, but a later invalid
    // change must leave the entire old file, including its inode, untouched.
    for (change, error) in [
        (
            "credential",
            b"credential_update_not_restrictive\n".as_slice(),
        ),
        ("subject", b"credential_subjects_changed\n".as_slice()),
        (
            "administrator",
            b"credential_administrator_changed\n".as_slice(),
        ),
    ] {
        let mut candidate: serde_json::Value = serde_json::from_str(&original_payload).unwrap();
        candidate["subjects"][0]["credentialHash"] = serde_json::Value::Null;
        match change {
            "credential" => candidate["subjects"][1]["credentialHash"] = "c".repeat(64).into(),
            "subject" => candidate["subjects"][1]["id"] = "subject:other".into(),
            "administrator" => candidate["administrator"]["id"] = "administrator:other".into(),
            _ => unreachable!(),
        }
        let candidate = sign_policy(&fixture, &candidate.to_string());
        let result = publish(
            &fixture,
            &path,
            &original.hash,
            &candidate,
            OutputMode::Capture,
            true,
        );
        assert_publication(&result, 1, b"", error);
        assert_eq!(file_state(&path), before);
    }

    let directory_lock = fs::File::open(&fixture.0).unwrap();
    directory_lock.try_lock().unwrap();
    let busy = publish(
        &fixture,
        &path,
        &original.hash,
        &revoked,
        OutputMode::Capture,
        true,
    );
    assert_publication(&busy, 1, b"", b"credential_publication_busy\n");
    assert_eq!(file_state(&path), before);
    drop(directory_lock);
    let installed = publish(
        &fixture,
        &path,
        &original.hash,
        &revoked,
        OutputMode::Capture,
        true,
    );
    assert_publication(
        &installed,
        0,
        format!("configuration_published {}\n", revoked.hash).as_bytes(),
        b"",
    );
    assert_eq!(fs::read(&path).unwrap(), revoked.envelope);
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert_ne!(fs::metadata(&path).unwrap().ino(), before.1);
    check_current(&fixture, &revoked.hash, b"");
    check_current(
        &fixture,
        &original.hash,
        b"credential_checkpoint_mismatch\n",
    );
    let after = file_state(&path);

    let replay = publish(
        &fixture,
        &path,
        &original.hash,
        &revoked,
        OutputMode::Capture,
        true,
    );
    assert_publication(&replay, 1, b"", b"credential_checkpoint_mismatch\n");
    let restore = publish(
        &fixture,
        &path,
        &revoked.hash,
        &original,
        OutputMode::Capture,
        true,
    );
    assert_publication(&restore, 1, b"", b"credential_update_not_restrictive\n");
    assert_eq!(file_state(&path), after);

    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let all_revoked = sign_policy(&fixture, &restricted.to_string());
    let lost_response = publish(
        &fixture,
        &path,
        &revoked.hash,
        &all_revoked,
        OutputMode::Disconnected,
        true,
    );
    assert_publication(&lost_response, 1, b"", b"credential_publication_unknown\n");
    // A lost success reply must not cause rollback. Formal reconciliation uses
    // both digests retained before publishing, never a pin learned from disk.
    assert_eq!(fs::read(&path).unwrap(), all_revoked.envelope);
    let after_unknown = file_state(&path);
    let reconciled = reconciliation::reconcile(
        &fixture,
        &path,
        &revoked.hash,
        &all_revoked.hash,
        OutputMode::Capture,
    );
    assert_publication(
        &reconciled,
        0,
        format!("configuration_reconciled new {}\n", all_revoked.hash).as_bytes(),
        b"",
    );
    assert_eq!(file_state(&path), after_unknown);
    check_current(&fixture, &all_revoked.hash, b"");
    check_current(&fixture, &revoked.hash, b"credential_checkpoint_mismatch\n");
    assert_eq!(directory_entries(&fixture.0), entries_before);
}

#[test]
fn publication_rejects_unsafe_paths_and_input_sources_then_corrected_material_publishes() {
    let fixture = StartupDirectory::new();
    let path = fixture.0.join("credentials.json");
    let original_payload = bootstrap_payload();
    let original = sign_policy(&fixture, &original_payload);
    fixture.write("credentials.json", &original.envelope, 0o600);
    let mut candidate: serde_json::Value = serde_json::from_str(&original_payload).unwrap();
    candidate["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let restricted = sign_policy(&fixture, &candidate.to_string());
    let before = file_state(&path);
    for suffix in ["/", "/.", "/.."] {
        let mut invalid = path.as_os_str().to_os_string();
        invalid.push(suffix);
        let result = publish(
            &fixture,
            Path::new(&invalid),
            &original.hash,
            &restricted,
            OutputMode::Capture,
            true,
        );
        assert_publication(&result, 1, b"", b"credential_publication_invalid_target\n");
        assert_eq!(file_state(&path), before);
    }
    fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o755)).unwrap();
    let result = publish(
        &fixture,
        &path,
        &original.hash,
        &restricted,
        OutputMode::Capture,
        true,
    );
    fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o700)).unwrap();
    assert_publication(&result, 1, b"", b"credential_publication_invalid_target\n");
    assert_eq!(file_state(&path), before);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let non_private = file_state(&path);
    let result = publish(
        &fixture,
        &path,
        &original.hash,
        &restricted,
        OutputMode::Capture,
        true,
    );
    assert_publication(&result, 1, b"", b"credential_publication_invalid_target\n");
    assert_eq!(file_state(&path), non_private);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let linked = fixture.0.join("credentials.linked");
    fs::hard_link(&path, &linked).unwrap();
    let hard_linked = file_state(&path);
    let result = publish(
        &fixture,
        &path,
        &original.hash,
        &restricted,
        OutputMode::Capture,
        true,
    );
    assert_publication(&result, 1, b"", b"credential_publication_invalid_target\n");
    assert_eq!(file_state(&path), hard_linked);
    fs::remove_file(linked).unwrap();
    let saved = fixture.0.join("credentials.saved");
    fs::rename(&path, &saved).unwrap();
    symlink(&saved, &path).unwrap();
    let result = publish(
        &fixture,
        &path,
        &original.hash,
        &restricted,
        OutputMode::Capture,
        true,
    );
    assert_publication(&result, 1, b"", b"credential_publication_invalid_target\n");
    assert_eq!(file_state(&saved), before);
    assert!(
        fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    fs::remove_file(&path).unwrap();
    let result = publish(
        &fixture,
        &path,
        &original.hash,
        &restricted,
        OutputMode::Capture,
        true,
    );
    assert_publication(&result, 1, b"", b"credential_publication_invalid_target\n");
    assert!(!path.exists());
    assert_eq!(file_state(&saved), before);
    fs::rename(&saved, &path).unwrap();
    let parent_link = fixture.0.join("parent.link");
    symlink(&fixture.0, &parent_link).unwrap();
    let result = publish(
        &fixture,
        &parent_link.join("credentials.json"),
        &original.hash,
        &restricted,
        OutputMode::Capture,
        true,
    );
    assert_publication(&result, 1, b"", b"credential_publication_invalid_target\n");
    assert_eq!(file_state(&path), before);
    fs::remove_file(parent_link).unwrap();

    fixture.write("publication-input.fixture", &restricted.envelope, 0o600);
    let source = fixture.0.join("publication-input.fixture");
    let input = fs::File::open(&source).unwrap();
    let mut observer = input.try_clone().unwrap();
    let mut command = publication_command(&fixture, &path, &original.hash, &restricted.hash);
    command.stdin(Stdio::from(input));
    let owner = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let result = owner.finish(Duration::from_secs(5)).unwrap();
    assert_publication(&result, 1, b"", b"publication_input_requires_pipe\n");
    assert_eq!(observer.stream_position().unwrap(), 0);
    drop(observer);
    fs::remove_file(source).unwrap();
    assert_eq!(file_state(&path), before);
    let too_large = Policy {
        hash: restricted.hash.clone(),
        envelope: vec![b' '; MAX_BOOTSTRAP_BYTES + 1],
    };
    let result = publish(
        &fixture,
        &path,
        &original.hash,
        &too_large,
        OutputMode::Capture,
        false,
    );
    assert_publication(&result, 1, b"", b"invalid_publication_input\n");
    assert_eq!(file_state(&path), before);
    let result = publish(
        &fixture,
        &path,
        &original.hash,
        &restricted,
        OutputMode::Capture,
        true,
    );
    assert_publication(
        &result,
        0,
        format!("configuration_published {}\n", restricted.hash).as_bytes(),
        b"",
    );
    check_current(&fixture, &restricted.hash, b"");
    assert!(!fixture.0.join("worker-started").exists());
}
