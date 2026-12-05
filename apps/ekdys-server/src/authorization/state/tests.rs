use super::codec::{
    BASELINE_OFFSET, DICTIONARY_OFFSET, DOMAIN, ENVELOPE_BYTES, HISTORY_OFFSET, PLAINTEXT_BYTES,
};
use super::*;
use std::{
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use zeroize::Zeroizing;

const BINDING: [u8; 32] = [23; 32];

mod archive_transfer;

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-authorization-state-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("state directory creation failed: {error}"),
            }
        }
    }

    fn path(&self) -> PathBuf {
        self.0.join("authorization.enc")
    }

    fn initialize(&self) -> (AuthorizationKey, String, AuthorizationStateStore) {
        let key = AuthorizationKey::new(Zeroizing::new([71; 32]));
        let hash = AuthorizationStateStore::initialize(&self.path(), &key, &BINDING).unwrap();
        let store = AuthorizationStateStore::load(&self.path(), &hash, &key, &BINDING).unwrap();
        (key, hash, store)
    }

    fn write(&self, bytes: &[u8]) {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(self.path())
            .unwrap();
        file.write_all(bytes).unwrap();
        file.set_permissions(Permissions::from_mode(0o600)).unwrap();
    }

    fn assert_only_target(&self) {
        let entries: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from("authorization.enc")]);
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            result.expect("state directory cleanup failed");
        }
    }
}

fn file_identity(path: &Path) -> (u64, u64, i64, i64, Vec<u8>) {
    let metadata = fs::metadata(path).unwrap();
    (
        metadata.dev(),
        metadata.ino(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        fs::read(path).unwrap(),
    )
}

#[test]
fn encrypted_archive_is_exact_repeatable_and_never_replaces_an_older_copy() {
    let directory = Directory::new();
    let archived = Directory::new();
    let next_archive = Directory::new();
    let (key, _, mut store) = directory.initialize();
    let permission = PermissionKey([8; 32]);
    let unlock = store.prepare(false, &key).unwrap();
    store.commit(&unlock, &key).unwrap();
    let allow = store.prepare_permission(permission, true, &key).unwrap();
    store.commit(&allow, &key).unwrap();
    let current = file_identity(&directory.path());

    let receipt = store.archive(&key, &archived.path()).unwrap();
    assert_eq!(receipt.revision(), 3);
    assert_eq!(receipt.count(), 2);
    assert_eq!(receipt.hash(), store.expected_hash());
    assert_eq!(fs::read(archived.path()).unwrap(), current.4);
    assert_eq!(file_identity(&directory.path()), current);
    let saved = file_identity(&archived.path());
    let repeated = store.archive(&key, &archived.path()).unwrap();
    assert_eq!(repeated.hash(), receipt.hash());
    assert_eq!(file_identity(&archived.path()), saved);
    assert_eq!(file_identity(&directory.path()), current);

    let deny = store.prepare_permission(permission, false, &key).unwrap();
    store.commit(&deny, &key).unwrap();
    let later = file_identity(&directory.path());
    assert_eq!(
        store.archive(&key, &archived.path()).err(),
        Some("authorization_archive_exists")
    );
    assert_eq!(file_identity(&archived.path()), saved);
    assert_eq!(file_identity(&directory.path()), later);
    let next = store.archive(&key, &next_archive.path()).unwrap();
    assert_eq!(next.revision(), 4);
    assert_eq!(next.count(), 3);
    assert_eq!(next.hash(), deny.hash());
    assert_eq!(fs::read(next_archive.path()).unwrap(), later.4);
    assert_eq!(file_identity(&directory.path()), later);
    drop(store);

    let mut reopened =
        AuthorizationStateStore::load(&directory.path(), next.hash(), &key, &BINDING).unwrap();
    reopened.verify_current(&key).unwrap();
    assert_eq!(reopened.state().decision(permission), Some(false));
    assert_eq!(reopened.state().history().len(), 3);
    assert!(!reopened.state().locked());
    directory.assert_only_target();
    archived.assert_only_target();
    next_archive.assert_only_target();
}

#[test]
fn archive_failures_preserve_current_authority_and_release_the_destination_lease() {
    let directory = Directory::new();
    let archived = Directory::new();
    let (key, _, mut store) = directory.initialize();
    let unlock = store.prepare(false, &key).unwrap();
    store.commit(&unlock, &key).unwrap();
    let before = file_identity(&directory.path());
    assert_eq!(
        store.archive(&key, &directory.0.join("copy.enc")).err(),
        Some("authorization_archive_invalid_target")
    );
    let held = Target::open(&archived.path(), Role::AuthorizationArchive).unwrap();
    held.lock().unwrap();
    assert_eq!(
        store.archive(&key, &archived.path()).err(),
        Some("authorization_archive_busy")
    );
    assert!(!archived.path().exists());
    assert_eq!(file_identity(&directory.path()), before);
    drop(held);

    archived.write(b"different encrypted material");
    let different = file_identity(&archived.path());
    assert_eq!(
        store.archive(&key, &archived.path()).err(),
        Some("authorization_archive_exists")
    );
    assert_eq!(file_identity(&archived.path()), different);
    fs::remove_file(archived.path()).unwrap();
    symlink(directory.path(), archived.path()).unwrap();
    assert_eq!(
        store.archive(&key, &archived.path()).err(),
        Some("authorization_archive_invalid_target")
    );
    fs::remove_file(archived.path()).unwrap();
    fs::hard_link(directory.path(), archived.path()).unwrap();
    assert_eq!(
        store.archive(&key, &archived.path()).err(),
        Some("authorization_state_invalid_target")
    );
    fs::remove_file(archived.path()).unwrap();
    // The same-user hardlink bypass retired the original state owner. Archive
    // rejection does not adopt it, and only a fresh load can resume afterward.
    assert_eq!(
        store.prepare(false, &key).err(),
        Some("authorization_state_retired")
    );
    let state_hash = store.expected_hash();
    drop(store);
    let mut store =
        AuthorizationStateStore::load(&directory.path(), &state_hash, &key, &BINDING).unwrap();

    for (bytes, mode, expected) in [
        (
            b"mismatched".as_slice(),
            0o644,
            "authorization_archive_permissions",
        ),
        (b"\xff".as_slice(), 0o600, "invalid_authorization_archive"),
    ] {
        archived.write(bytes);
        fs::set_permissions(archived.path(), Permissions::from_mode(mode)).unwrap();
        let damaged = file_identity(&archived.path());
        assert_eq!(store.archive(&key, &archived.path()).err(), Some(expected));
        assert_eq!(file_identity(&archived.path()), damaged);
        assert_eq!(file_identity(&directory.path()), before);
        fs::remove_file(archived.path()).unwrap();
    }
    archived.write(&vec![b'0'; 4097]);
    assert_eq!(
        store.archive(&key, &archived.path()).err(),
        Some("invalid_authorization_archive")
    );
    fs::remove_file(archived.path()).unwrap();
    let receipt = store.archive(&key, &archived.path()).unwrap();
    assert_eq!(receipt.hash(), state_hash);
    assert_eq!(file_identity(&directory.path()), before);
    directory.assert_only_target();
    archived.assert_only_target();
}

#[test]
fn archive_location_checks_actual_directory_identity_before_creating_any_file() {
    let archived = Directory::new();
    let state = Directory::new();
    let configuration = Directory::new();
    let checkpoint = Directory::new();
    assert_eq!(
        validate_archive_location(
            &archived.path(),
            &state.path(),
            &configuration.path(),
            &checkpoint.path(),
        ),
        Ok(())
    );
    for reused in [&state, &configuration, &checkpoint] {
        assert_eq!(
            validate_archive_location(
                &reused.0.join("./history.enc"),
                &state.path(),
                &configuration.path(),
                &checkpoint.path(),
            ),
            Err("authorization_archive_invalid_target")
        );
    }
    fs::set_permissions(&archived.0, Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        validate_archive_location(
            &archived.path(),
            &state.path(),
            &configuration.path(),
            &checkpoint.path(),
        ),
        Err("authorization_archive_invalid_target")
    );
    assert!(!archived.path().exists());
    fs::set_permissions(&archived.0, Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn archive_authenticates_current_content_before_copying_and_never_resets_after_failure() {
    let directory = Directory::new();
    let archived = Directory::new();
    let (key, state_hash, mut store) = directory.initialize();
    let before = file_identity(&directory.path());
    let wrong_key = AuthorizationKey::new(Zeroizing::new([72; 32]));
    assert_eq!(
        store.archive(&wrong_key, &archived.path()).err(),
        Some("authorization_state_integrity")
    );
    assert!(!archived.path().exists());
    assert_eq!(file_identity(&directory.path()), before);
    assert_eq!(
        store.archive(&key, &archived.path()).err(),
        Some("authorization_state_retired")
    );
    drop(store);
    let mut store =
        AuthorizationStateStore::load(&directory.path(), &state_hash, &key, &BINDING).unwrap();
    let competing = store.prepare(false, &key).unwrap();
    directory.write(competing.ciphertext().as_bytes());
    let replaced = file_identity(&directory.path());
    assert_eq!(
        store.archive(&key, &archived.path()).err(),
        Some("authorization_state_mismatch")
    );
    assert!(!archived.path().exists());
    assert_eq!(file_identity(&directory.path()), replaced);
    drop(store);
    let mut store =
        AuthorizationStateStore::load(&directory.path(), competing.hash(), &key, &BINDING).unwrap();
    let receipt = store.archive(&key, &archived.path()).unwrap();
    assert_eq!(receipt.revision(), 2);
    assert_eq!(receipt.count(), 1);
    assert_eq!(receipt.hash(), competing.hash());
    assert_eq!(file_identity(&directory.path()), replaced);
    let saved = file_identity(&archived.path());
    let mut plaintext = [0; PLAINTEXT_BYTES];
    plaintext[0] = 1;
    let old_domain = encrypted_plaintext(
        &key,
        b"Ekdys persistent authorization state\0\x01",
        &mut plaintext,
    );
    directory.write(old_domain.as_bytes());
    assert_eq!(
        store.archive(&key, &archived.path()).err(),
        Some("authorization_state_mismatch")
    );
    assert_eq!(file_identity(&archived.path()), saved);
    drop(store);
    assert_eq!(
        AuthorizationStateStore::load(
            &directory.path(),
            &encode_hex(&hash(&old_domain)),
            &key,
            &BINDING,
        )
        .err(),
        Some("authorization_state_integrity")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), old_domain.as_bytes());
    directory.assert_only_target();
    archived.assert_only_target();
}

#[test]
fn locked_initialization_unlock_relock_and_restart_require_exact_current_receipt() {
    let directory = Directory::new();
    let (key, initial_hash, store) = directory.initialize();
    assert!(store.state().locked());
    assert_eq!(store.state().revision(), 1);
    let original = fs::read(directory.path()).unwrap();
    assert_eq!(original.len(), CIPHERTEXT_CHARS);
    drop(store);
    assert_eq!(
        AuthorizationStateStore::initialize(&directory.path(), &key, &BINDING).unwrap(),
        initial_hash
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);

    let mut store =
        AuthorizationStateStore::load(&directory.path(), &initial_hash, &key, &BINDING).unwrap();
    let unlock = store.prepare(false, &key).unwrap();
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    assert!(!unlock.locked());
    assert_eq!(unlock.revision(), 2);
    store.commit(&unlock, &key).unwrap();
    assert!(!store.state().locked());
    assert_eq!(store.expected_hash(), unlock.hash());
    drop(store);
    assert_eq!(
        AuthorizationStateStore::initialize(&directory.path(), &key, &BINDING).err(),
        Some("authorization_state_exists")
    );
    assert_eq!(
        AuthorizationStateStore::load(&directory.path(), &initial_hash, &key, &BINDING).err(),
        Some("authorization_state_mismatch")
    );
    let mut restarted =
        AuthorizationStateStore::load(&directory.path(), unlock.hash(), &key, &BINDING).unwrap();
    let lock = restarted.prepare(true, &key).unwrap();
    restarted.commit(&lock, &key).unwrap();
    assert!(restarted.state().locked());
    assert_eq!(restarted.state().revision(), 3);
    assert_eq!(
        restarted.commit(&unlock, &key),
        Err("authorization_state_transition_invalid")
    );
    let same_lock = restarted.prepare(true, &key).unwrap();
    assert_eq!(same_lock.revision(), 4);
    restarted.commit(&same_lock, &key).unwrap();
    drop(restarted);
    assert_eq!(
        AuthorizationStateStore::initialize(&directory.path(), &key, &BINDING).err(),
        Some("authorization_state_exists")
    );
    let final_store =
        AuthorizationStateStore::load(&directory.path(), same_lock.hash(), &key, &BINDING).unwrap();
    assert!(final_store.state().locked());
    directory.assert_only_target();
}

#[test]
fn lost_initial_receipt_is_confirmed_only_with_the_same_key_and_context() {
    let directory = Directory::new();
    let key = AuthorizationKey::new(Zeroizing::new([71; 32]));
    // The first caller loses its success response and retains no current pin.
    drop(AuthorizationStateStore::initialize(&directory.path(), &key, &BINDING).unwrap());
    let original = fs::read(directory.path()).unwrap();
    let wrong_key = AuthorizationKey::new(Zeroizing::new([72; 32]));
    for (selected_key, binding) in [(&wrong_key, BINDING), (&key, [24; 32])] {
        assert_eq!(
            AuthorizationStateStore::initialize(&directory.path(), selected_key, &binding).err(),
            Some("authorization_state_integrity")
        );
        assert_eq!(fs::read(directory.path()).unwrap(), original);
    }
    let confirmed = AuthorizationStateStore::initialize(&directory.path(), &key, &BINDING).unwrap();
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    let current =
        AuthorizationStateStore::load(&directory.path(), &confirmed, &key, &BINDING).unwrap();
    assert!(current.state().locked());
    assert_eq!(current.state().revision(), 1);
    directory.assert_only_target();
}

#[test]
fn live_directory_lease_excludes_second_service_and_offline_mutations_until_drop() {
    let directory = Directory::new();
    let (key, old_hash, mut store) = directory.initialize();
    let unlock = store.prepare(false, &key).unwrap();
    assert_eq!(
        AuthorizationStateStore::load(&directory.path(), &old_hash, &key, &BINDING).err(),
        Some("authorization_state_busy")
    );
    assert_eq!(
        AuthorizationStateStore::initialize(&directory.path(), &key, &BINDING).err(),
        Some("authorization_state_busy")
    );
    assert_eq!(
        AuthorizationStateStore::recover(
            &directory.path(),
            &old_hash,
            unlock.hash(),
            unlock.ciphertext(),
            &key,
            &BINDING,
        )
        .err(),
        Some("authorization_state_busy")
    );
    // The existing owner uses its held lease; commit must not reacquire it.
    store.commit(&unlock, &key).unwrap();
    assert!(!store.state().locked());
    assert_eq!(
        AuthorizationStateStore::load(&directory.path(), unlock.hash(), &key, &BINDING).err(),
        Some("authorization_state_busy")
    );
    drop(store);
    let recovered = AuthorizationStateStore::recover(
        &directory.path(),
        &old_hash,
        unlock.hash(),
        unlock.ciphertext(),
        &key,
        &BINDING,
    )
    .unwrap();
    assert!(!recovered.state().locked());
    assert_eq!(
        AuthorizationStateStore::load(&directory.path(), unlock.hash(), &key, &BINDING).err(),
        Some("authorization_state_busy")
    );
    drop(recovered);
    let restarted =
        AuthorizationStateStore::load(&directory.path(), unlock.hash(), &key, &BINDING).unwrap();
    assert!(!restarted.state().locked());
    directory.assert_only_target();
}

#[test]
fn state_directory_is_distinct_from_credential_and_checkpoint_directories() {
    let state = Directory::new();
    let configuration = Directory::new();
    let checkpoint = Directory::new();
    assert_eq!(
        validate_location(&state.path(), &configuration.path(), &checkpoint.path()),
        Ok(())
    );
    assert_eq!(
        validate_location(
            &state.path(),
            &state.0.join("credentials.json"),
            &checkpoint.path()
        ),
        Err("authorization_state_invalid_target")
    );
    assert_eq!(
        validate_location(
            &state.path(),
            &configuration.path(),
            &state.0.join("./checkpoint.json")
        ),
        Err("authorization_state_invalid_target")
    );
    assert!(!state.path().exists());
}

#[test]
fn retained_candidate_recovers_old_or_new_but_never_replaces_a_third_state() {
    let directory = Directory::new();
    let (key, old_hash, store) = directory.initialize();
    let candidate = store.prepare(false, &key).unwrap();
    drop(store);
    let recovered = AuthorizationStateStore::recover(
        &directory.path(),
        &old_hash,
        candidate.hash(),
        candidate.ciphertext(),
        &key,
        &BINDING,
    )
    .unwrap();
    assert!(!recovered.state().locked());
    let installed = fs::read(directory.path()).unwrap();
    drop(recovered);
    let confirmation = AuthorizationStateStore::recover(
        &directory.path(),
        &old_hash,
        candidate.hash(),
        candidate.ciphertext(),
        &key,
        &BINDING,
    )
    .unwrap();
    assert_eq!(confirmation.state().revision(), 2);
    assert_eq!(fs::read(directory.path()).unwrap(), installed);
    drop(confirmation);

    let wrong_key = AuthorizationKey::new(Zeroizing::new([72; 32]));
    assert_eq!(
        AuthorizationStateStore::recover(
            &directory.path(),
            &old_hash,
            candidate.hash(),
            candidate.ciphertext(),
            &wrong_key,
            &BINDING,
        )
        .err(),
        Some("authorization_state_integrity")
    );
    let mut recovered =
        AuthorizationStateStore::load(&directory.path(), candidate.hash(), &key, &BINDING).unwrap();
    let relock = recovered.prepare(true, &key).unwrap();
    recovered.commit(&relock, &key).unwrap();
    let third = fs::read(directory.path()).unwrap();
    drop(recovered);
    assert_eq!(
        AuthorizationStateStore::recover(
            &directory.path(),
            &old_hash,
            candidate.hash(),
            candidate.ciphertext(),
            &key,
            &BINDING,
        )
        .err(),
        Some("authorization_state_mismatch")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), third);
    directory.assert_only_target();
}

#[test]
fn drift_retires_the_old_owner_and_only_exact_explicit_recovery_can_continue() {
    let directory = Directory::new();
    let (key, old_hash, mut store) = directory.initialize();
    let first = store.prepare(false, &key).unwrap();
    let competing = store.prepare(true, &key).unwrap();
    // A same-user writer can ignore advisory directory locks. This deliberately
    // bypasses the cooperating Store API and must still be detected at commit.
    directory.write(competing.ciphertext().as_bytes());
    let installed = fs::read(directory.path()).unwrap();
    assert_eq!(
        store.commit(&first, &key),
        Err("authorization_state_mismatch")
    );
    assert_eq!(
        store.prepare(false, &key).err(),
        Some("authorization_state_retired")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), installed);
    drop(store);
    assert_eq!(
        AuthorizationStateStore::recover(
            &directory.path(),
            &old_hash,
            first.hash(),
            first.ciphertext(),
            &key,
            &BINDING,
        )
        .err(),
        Some("authorization_state_mismatch")
    );
    let restarted =
        AuthorizationStateStore::load(&directory.path(), competing.hash(), &key, &BINDING).unwrap();
    assert!(restarted.state().locked());
    directory.assert_only_target();
}

#[test]
fn integrity_context_and_exact_encoding_fail_without_replacing_ciphertext() {
    let directory = Directory::new();
    let (key, old_hash, store) = directory.initialize();
    let original = fs::read(directory.path()).unwrap();
    let candidate = store.prepare(false, &key).unwrap();
    drop(store);
    let wrong_key = AuthorizationKey::new(Zeroizing::new([72; 32]));
    for (selected_key, binding) in [(&wrong_key, BINDING), (&key, [24; 32])] {
        assert_eq!(
            AuthorizationStateStore::load(&directory.path(), &old_hash, selected_key, &binding)
                .err(),
            Some("authorization_state_integrity")
        );
        assert_eq!(fs::read(directory.path()).unwrap(), original);
    }
    let mut corrupted = candidate.ciphertext().to_owned();
    corrupted.replace_range(80..81, if &corrupted[80..81] == "0" { "1" } else { "0" });
    assert_eq!(
        AuthorizationStateStore::recover(
            &directory.path(),
            &old_hash,
            &encode_hex(&hash(&corrupted)),
            &corrupted,
            &key,
            &BINDING,
        )
        .err(),
        Some("authorization_state_integrity")
    );
    for invalid in [
        format!("{}\n", candidate.ciphertext()),
        candidate.ciphertext()[..CIPHERTEXT_CHARS - 1].to_owned(),
        "f".repeat(CIPHERTEXT_CHARS + 1),
        "A".repeat(CIPHERTEXT_CHARS),
    ] {
        assert_eq!(
            AuthorizationStateStore::recover(
                &directory.path(),
                &old_hash,
                &encode_hex(&hash(&invalid)),
                &invalid,
                &key,
                &BINDING,
            )
            .err(),
            Some("invalid_authorization_state")
        );
    }
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    directory.assert_only_target();
}

fn encrypted_plaintext(
    key: &AuthorizationKey,
    domain: &[u8],
    plaintext: &mut [u8; PLAINTEXT_BYTES],
) -> String {
    let mut envelope = [0; ENVELOPE_BYTES];
    key.seal_payload(domain, &BINDING, plaintext, &mut envelope)
        .unwrap();
    encode_hex(&envelope)
}

#[test]
fn authenticated_noncanonical_histories_reject_then_the_complete_history_reopens() {
    let directory = Directory::new();
    let (key, _, _) = directory.initialize();
    // A complete authenticated history with two permissions in first-use order:
    // unlock, allow the first, deny the first, allow the second.
    let mut valid = [0; PLAINTEXT_BYTES];
    valid[0] = 1;
    valid[1] = 2;
    valid[2..4].copy_from_slice(&4u16.to_be_bytes());
    valid[4..36].fill(19);
    valid[36..44].copy_from_slice(&1u64.to_be_bytes());
    valid[DICTIONARY_OFFSET..DICTIONARY_OFFSET + 32].fill(8);
    valid[DICTIONARY_OFFSET + 32..DICTIONARY_OFFSET + 64].fill(9);
    valid[HISTORY_OFFSET..HISTORY_OFFSET + 4].copy_from_slice(&[1, 0x10, 0x20, 0x11]);
    let mut invalid = Vec::new();
    for (label, offset, byte) in [
        ("format", 0, 2),
        ("dictionary count", 1, 17),
        ("initial baseline count", 77, 1),
        ("baseline lock encoding", 76, 2),
        ("initial baseline unlocked", 76, 1),
        ("reserved header", 78, 1),
        ("unused baseline slot", BASELINE_OFFSET, 1),
        ("initial segment anchor", 44, 1),
        ("unused dictionary slot", DICTIONARY_OFFSET + 64, 1),
        ("reserved suffix", PLAINTEXT_BYTES - 1, 1),
        ("unused history slot", HISTORY_OFFSET + 4, 1),
        ("reserved action", HISTORY_OFFSET, 2),
        ("reserved action high bits", HISTORY_OFFSET, 0x30),
        ("out of dictionary", HISTORY_OFFSET + 1, 0x12),
        ("first reference skips index", HISTORY_OFFSET + 1, 0x11),
        ("unreferenced dictionary key", HISTORY_OFFSET + 3, 0x10),
    ] {
        let mut plaintext = valid;
        plaintext[offset] = byte;
        invalid.push((label, plaintext));
    }
    let mut duplicate = valid;
    duplicate[DICTIONARY_OFFSET + 32..DICTIONARY_OFFSET + 64].fill(8);
    invalid.push(("duplicate key", duplicate));
    let mut too_many = valid;
    too_many[2..4].copy_from_slice(&257u16.to_be_bytes());
    invalid.push(("history count", too_many));
    let mut no_predecessor = valid;
    no_predecessor[4..36].fill(0);
    invalid.push(("noninitial zero predecessor", no_predecessor));
    let mut illicit_initial = [0; PLAINTEXT_BYTES];
    illicit_initial[0] = 1;
    illicit_initial[36..44].copy_from_slice(&1u64.to_be_bytes());
    illicit_initial[4] = 1;
    invalid.push(("initial nonzero predecessor", illicit_initial));
    for (label, mut plaintext) in invalid {
        let ciphertext = encrypted_plaintext(&key, DOMAIN, &mut plaintext);
        directory.write(ciphertext.as_bytes());
        assert_eq!(
            AuthorizationStateStore::load(
                &directory.path(),
                &encode_hex(&hash(&ciphertext)),
                &key,
                &BINDING,
            )
            .err(),
            Some("invalid_authorization_state"),
            "{label}",
        );
        assert_eq!(fs::read(directory.path()).unwrap(), ciphertext.as_bytes());
    }
    let ciphertext = encrypted_plaintext(&key, DOMAIN, &mut valid);
    directory.write(ciphertext.as_bytes());
    let reopened = AuthorizationStateStore::load(
        &directory.path(),
        &encode_hex(&hash(&ciphertext)),
        &key,
        &BINDING,
    )
    .unwrap();
    assert!(!reopened.state().locked());
    assert_eq!(reopened.state().revision(), 5);
    assert_eq!(reopened.state().history().len(), 4);
    assert_eq!(
        reopened.state().decision(PermissionKey([8; 32])),
        Some(false)
    );
    assert_eq!(
        reopened.state().decision(PermissionKey([9; 32])),
        Some(true)
    );
    directory.assert_only_target();
}

#[test]
fn old_snapshot_domains_and_administrator_policy_cannot_supply_history() {
    let directory = Directory::new();
    let (key, _, _) = directory.initialize();
    for domain in [
        &b"Ekdys durable whole-host authorization lock\0\x01"[..],
        &b"Ekdys persistent authorization state\0\x01"[..],
        &b"Ekdys persistent authorization history\0\x01"[..],
        &b"Ekdys confidential administrator authorization\0\x01"[..],
    ] {
        let mut plaintext = [0; PLAINTEXT_BYTES];
        plaintext[0] = 1;
        let ciphertext = encrypted_plaintext(&key, domain, &mut plaintext);
        directory.write(ciphertext.as_bytes());
        assert_eq!(
            AuthorizationStateStore::load(
                &directory.path(),
                &encode_hex(&hash(&ciphertext)),
                &key,
                &BINDING,
            )
            .err(),
            Some("authorization_state_integrity"),
        );
        assert_eq!(fs::read(directory.path()).unwrap(), ciphertext.as_bytes());
    }
    directory.assert_only_target();
}

#[test]
fn unsafe_files_and_missing_state_are_rejected_without_initialization_fallback() {
    let directory = Directory::new();
    let key = AuthorizationKey::new(Zeroizing::new([71; 32]));
    let expected = "a".repeat(64);
    assert!(AuthorizationStateStore::load(&directory.path(), &expected, &key, &BINDING).is_err());
    assert!(!directory.path().exists());
    assert_eq!(
        AuthorizationStateStore::load(&directory.path(), "bad", &key, &BINDING).err(),
        Some("invalid_authorization_state_hash")
    );
    let hash = AuthorizationStateStore::initialize(&directory.path(), &key, &BINDING).unwrap();
    let original = fs::read(directory.path()).unwrap();
    fs::set_permissions(directory.path(), Permissions::from_mode(0o644)).unwrap();
    assert!(AuthorizationStateStore::load(&directory.path(), &hash, &key, &BINDING).is_err());
    fs::set_permissions(directory.path(), Permissions::from_mode(0o600)).unwrap();
    let hardlink = directory.0.join("hardlink");
    fs::hard_link(directory.path(), &hardlink).unwrap();
    assert!(AuthorizationStateStore::load(&directory.path(), &hash, &key, &BINDING).is_err());
    fs::remove_file(hardlink).unwrap();
    let alias = directory.0.join("alias");
    symlink(directory.path(), &alias).unwrap();
    assert!(AuthorizationStateStore::load(&alias, &hash, &key, &BINDING).is_err());
    fs::remove_file(alias).unwrap();
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    directory.assert_only_target();
}

fn permission_package(scope: &str, purpose: &str, required: bool, source: &str) -> Package {
    let manifest = serde_json::json!({
        "formatVersion":1,"id":"dev.test.permissions","version":"0.1.1",
        "publisher":"dev.test","apiVersion":1,"target":"server","entry":"plugin.js",
        "permissions":[{"capability":"host.event.read","scope":scope,"purpose":purpose,"required":required}]
    }).to_string();
    crate::test_support::package(&manifest, source)
}

#[test]
fn exact_permission_choices_survive_lock_restart_and_require_new_successors() {
    let directory = Directory::new();
    let (key, _, mut store) = directory.initialize();
    let package = permission_package(
        "app:dev.test.application/main",
        "Handle synthetic input",
        true,
        "first",
    );
    let permission = PermissionKey::for_package(&package, Capability::EventRead).unwrap();
    assert!(PermissionKey::for_package(&package, Capability::AppHandle).is_err());
    assert_eq!(store.state().decision(permission), None);
    let unlock = store.prepare(false, &key).unwrap();
    store.commit(&unlock, &key).unwrap();
    let allow = store.prepare_permission(permission, true, &key).unwrap();
    assert_eq!(store.state().decision(permission), None);
    store.commit(&allow, &key).unwrap();
    assert_eq!(store.state().decision(permission), Some(true));
    assert!(!store.state().locked());
    let deny = store.prepare_permission(permission, false, &key).unwrap();
    store.commit(&deny, &key).unwrap();
    assert_eq!(store.state().decision(permission), Some(false));
    let lock = store.prepare(true, &key).unwrap();
    store.commit(&lock, &key).unwrap();
    let current = store.expected_hash();
    drop(store);
    let mut restarted =
        AuthorizationStateStore::load(&directory.path(), &current, &key, &BINDING).unwrap();
    assert!(restarted.state().locked());
    assert_eq!(restarted.state().decision(permission), Some(false));
    let unlock = restarted.prepare(false, &key).unwrap();
    restarted.commit(&unlock, &key).unwrap();
    assert_eq!(restarted.state().decision(permission), Some(false));
    let fresh = restarted
        .prepare_permission(permission, true, &key)
        .unwrap();
    restarted.commit(&fresh, &key).unwrap();
    assert_eq!(restarted.state().decision(permission), Some(true));
    assert!(
        restarted.state().history()
            == [
                AuthorizationDecision::Unlocked,
                AuthorizationDecision::Permission {
                    key: permission,
                    allowed: true
                },
                AuthorizationDecision::Permission {
                    key: permission,
                    allowed: false
                },
                AuthorizationDecision::Locked,
                AuthorizationDecision::Unlocked,
                AuthorizationDecision::Permission {
                    key: permission,
                    allowed: true
                },
            ]
    );
    assert_eq!(
        restarted.commit(&deny, &key),
        Err("authorization_state_transition_invalid")
    );
    for package in [
        permission_package(
            "app:dev.test.application/main",
            "Handle synthetic input",
            true,
            "changed",
        ),
        permission_package(
            "app:dev.test.application/main",
            "Another purpose",
            true,
            "first",
        ),
        permission_package(
            "app:dev.test.other/main",
            "Handle synthetic input",
            true,
            "first",
        ),
        permission_package(
            "app:dev.test.application/main",
            "Handle synthetic input",
            false,
            "first",
        ),
    ] {
        let replacement = PermissionKey::for_package(&package, Capability::EventRead).unwrap();
        assert!(replacement != permission);
        assert_eq!(restarted.state().decision(replacement), None);
    }
    directory.assert_only_target();
}

#[test]
fn decision_quota_never_evicts_choices_and_existing_choices_and_lock_remain_available() {
    let directory = Directory::new();
    let (key, _, mut store) = directory.initialize();
    for index in (0..MAX_DECISIONS).rev() {
        let permission = PermissionKey([index as u8; 32]);
        let candidate = store
            .prepare_permission(permission, index % 2 == 0, &key)
            .unwrap();
        store.commit(&candidate, &key).unwrap();
    }
    let original = fs::read(directory.path()).unwrap();
    let before = store.expected_hash();
    assert_eq!(
        store
            .prepare_permission(PermissionKey([99; 32]), true, &key)
            .err(),
        Some("authorization_decision_capacity")
    );
    assert_eq!(store.expected_hash(), before);
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    for index in 0..MAX_DECISIONS {
        assert_eq!(
            store.state().decision(PermissionKey([index as u8; 32])),
            Some(index % 2 == 0)
        );
    }
    let replace = store
        .prepare_permission(PermissionKey([0; 32]), false, &key)
        .unwrap();
    store.commit(&replace, &key).unwrap();
    let lock = store.prepare(true, &key).unwrap();
    store.commit(&lock, &key).unwrap();
    assert!(store.state().locked());
    assert_eq!(store.state().decision(PermissionKey([0; 32])), Some(false));
    directory.assert_only_target();
}

#[test]
fn permission_recovery_preserves_the_complete_prefix_and_rejects_same_final_state_rewrites() {
    let directory = Directory::new();
    let (key, _, mut store) = directory.initialize();
    let permission = PermissionKey([8; 32]);
    for allowed in [true, false] {
        let candidate = store.prepare_permission(permission, allowed, &key).unwrap();
        store.commit(&candidate, &key).unwrap();
    }
    let lock = store.prepare(true, &key).unwrap();
    store.commit(&lock, &key).unwrap();
    let original_hash = store.expected_hash();
    let choice = store.prepare_permission(permission, false, &key).unwrap();
    let expected_history = choice.state.history.clone();
    // The final state and revision are identical to the legitimate proposal,
    // but the first Allow was rewritten into Deny. Knowing the key is not an
    // API permission to rewrite already-retained history during forward recovery.
    let mut rewritten = expected_history.clone();
    rewritten[0] = AuthorizationDecision::Permission {
        key: permission,
        allowed: false,
    };
    let illicit = seal(
        AuthorizationState {
            previous_hash: store.hash,
            history: rewritten,
            ..store.state.clone()
        },
        &key,
        &BINDING,
    )
    .unwrap();
    assert_eq!(illicit.state.locked(), choice.state.locked());
    assert_eq!(
        illicit.state.decision(permission),
        choice.state.decision(permission)
    );
    let original = fs::read(directory.path()).unwrap();
    assert_eq!(
        store.commit(&illicit, &key),
        Err("authorization_state_transition_invalid")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    store.verify_current(&key).unwrap();
    drop(store);
    assert_eq!(
        AuthorizationStateStore::recover(
            &directory.path(),
            &original_hash,
            illicit.hash(),
            illicit.ciphertext(),
            &key,
            &BINDING,
        )
        .err(),
        Some("authorization_state_transition_invalid"),
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    let recovered = AuthorizationStateStore::recover(
        &directory.path(),
        &original_hash,
        choice.hash(),
        choice.ciphertext(),
        &key,
        &BINDING,
    )
    .unwrap();
    assert!(recovered.state().history() == expected_history);
    assert_eq!(recovered.state().decision(permission), Some(false));
    let installed = fs::read(directory.path()).unwrap();
    drop(recovered);
    let confirmation = AuthorizationStateStore::recover(
        &directory.path(),
        &original_hash,
        choice.hash(),
        choice.ciphertext(),
        &key,
        &BINDING,
    )
    .unwrap();
    assert!(confirmation.state().history() == expected_history);
    assert_eq!(fs::read(directory.path()).unwrap(), installed);
    drop(confirmation);
    let reopened =
        AuthorizationStateStore::load(&directory.path(), choice.hash(), &key, &BINDING).unwrap();
    assert!(reopened.state().history() == expected_history);
    directory.assert_only_target();
}

#[test]
fn full_history_keeps_every_choice_and_rejects_new_events_without_retiring_or_writing() {
    let directory = Directory::new();
    let archived = Directory::new();
    let (key, _, mut store) = directory.initialize();
    let permission = PermissionKey([8; 32]);
    let mut expected = Vec::new();
    for index in 0..MAX_HISTORY_ENTRIES {
        let decision = match index % 4 {
            0 => AuthorizationDecision::Permission {
                key: permission,
                allowed: true,
            },
            1 => AuthorizationDecision::Unlocked,
            2 => AuthorizationDecision::Permission {
                key: permission,
                allowed: false,
            },
            _ => AuthorizationDecision::Locked,
        };
        let candidate = match decision {
            AuthorizationDecision::Permission {
                key: target,
                allowed,
            } => store.prepare_permission(target, allowed, &key),
            AuthorizationDecision::Locked => store.prepare(true, &key),
            AuthorizationDecision::Unlocked => store.prepare(false, &key),
        }
        .unwrap();
        store.commit(&candidate, &key).unwrap();
        expected.push(decision);
    }
    assert!(store.state().history() == expected);
    assert_eq!(store.state().revision(), 257);
    assert!(store.state().locked());
    assert_eq!(store.state().decision(permission), Some(false));
    let before = fs::read(directory.path()).unwrap();
    let current_identity = file_identity(&directory.path());
    let current_hash = store.expected_hash();
    let receipt = store.archive(&key, &archived.path()).unwrap();
    assert_eq!(receipt.revision(), 257);
    assert_eq!(receipt.count(), MAX_HISTORY_ENTRIES);
    assert_eq!(receipt.hash(), current_hash);
    assert_eq!(fs::read(archived.path()).unwrap(), before);
    assert_eq!(file_identity(&directory.path()), current_identity);
    for locked in [true, false] {
        assert_eq!(
            store.prepare(locked, &key).err(),
            Some("authorization_history_capacity")
        );
    }
    for allowed in [true, false] {
        assert_eq!(
            store.prepare_permission(permission, allowed, &key).err(),
            Some("authorization_history_capacity"),
        );
    }
    store.verify_current(&key).unwrap();
    assert_eq!(store.expected_hash(), current_hash);
    assert!(store.state().history() == expected);
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    drop(store);
    let mut reopened =
        AuthorizationStateStore::load(&directory.path(), &current_hash, &key, &BINDING).unwrap();
    reopened.verify_current(&key).unwrap();
    assert!(reopened.state().history() == expected);
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    directory.assert_only_target();
    archived.assert_only_target();
}

#[test]
fn current_verification_is_read_only_and_retires_on_integrity_or_file_failures() {
    for damaged in [false, true] {
        let directory = Directory::new();
        let (key, _, mut store) = directory.initialize();
        let permission = PermissionKey([8; 32]);
        let allow = store.prepare_permission(permission, true, &key).unwrap();
        store.commit(&allow, &key).unwrap();
        let current = store.expected_hash();
        let before = fs::read(directory.path()).unwrap();
        store.verify_current(&key).unwrap();
        assert_eq!(store.expected_hash(), current);
        assert_eq!(fs::read(directory.path()).unwrap(), before);
        if damaged {
            let wrong_key = AuthorizationKey::new(Zeroizing::new([72; 32]));
            assert_eq!(
                store.verify_current(&wrong_key),
                Err("authorization_state_integrity")
            );
        } else {
            fs::set_permissions(directory.path(), Permissions::from_mode(0o644)).unwrap();
            assert_eq!(
                store.verify_current(&key),
                Err("authorization_state_permissions")
            );
            fs::set_permissions(directory.path(), Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(
            store.verify_current(&key),
            Err("authorization_state_retired")
        );
        assert_eq!(
            store.prepare(false, &key).err(),
            Some("authorization_state_retired")
        );
        assert_eq!(fs::read(directory.path()).unwrap(), before);
        drop(store);
        let mut reopened =
            AuthorizationStateStore::load(&directory.path(), &current, &key, &BINDING).unwrap();
        reopened.verify_current(&key).unwrap();
        assert_eq!(reopened.state().decision(permission), Some(true));
        directory.assert_only_target();
    }
}

fn fill_segment(store: &mut AuthorizationStateStore, key: &AuthorizationKey) {
    for index in store.state().history().len()..MAX_HISTORY_ENTRIES {
        let candidate = if index < MAX_DECISIONS {
            store.prepare_permission(
                PermissionKey([(MAX_DECISIONS - index - 1) as u8; 32]),
                index % 2 == 0,
                key,
            )
        } else {
            match index % 4 {
                0 => store.prepare_permission(PermissionKey([0; 32]), true, key),
                1 => store.prepare(false, key),
                2 => store.prepare_permission(PermissionKey([0; 32]), false, key),
                _ => store.prepare(true, key),
            }
        }
        .unwrap();
        store.commit(&candidate, key).unwrap();
    }
}

#[test]
fn two_full_segments_rotate_without_losing_choices_revision_or_archived_history() {
    let directory = Directory::new();
    let archives = [Directory::new(), Directory::new()];
    let unused_archive = Directory::new();
    let (key, _, mut store) = directory.initialize();
    assert_eq!(
        store.prepare_rotation(&key, &unused_archive.path()).err(),
        Some("authorization_rotation_not_ready")
    );
    assert!(!unused_archive.path().exists());

    for (segment, archive) in archives.iter().enumerate() {
        fill_segment(&mut store, &key);
        let old_hash = store.expected_hash();
        let old_state = store.state().clone();
        let old_file = file_identity(&directory.path());
        let revision = 1 + (segment as u64 + 1) * MAX_HISTORY_ENTRIES as u64;
        assert_eq!(store.state().revision(), revision);
        assert_eq!(
            store.prepare(false, &key).err(),
            Some("authorization_history_capacity")
        );
        let candidate = store.prepare_rotation(&key, &archive.path()).unwrap();
        assert_eq!(candidate.revision(), revision);
        assert!(candidate.locked());
        assert_eq!(candidate.state.history().len(), 0);
        assert_eq!(candidate.state.base_revision(), revision);
        assert_eq!(candidate.state.previous_segment_hash(), old_hash);
        assert!(candidate.state.baseline_decisions == old_state.effective_decisions().unwrap());
        assert_eq!(file_identity(&directory.path()), old_file);
        let archived_file = file_identity(&archive.path());
        assert_eq!(archived_file.4, old_file.4);
        assert_eq!(
            store.commit(&candidate, &key),
            Err("authorization_state_transition_invalid")
        );
        // The lease excludes another committing owner even with a valid proposal.
        assert_eq!(
            AuthorizationStateStore::commit_rotation(
                &directory.path(),
                &old_hash,
                candidate.hash(),
                candidate.ciphertext(),
                &key,
                &BINDING,
                &archive.path(),
            )
            .err(),
            Some("authorization_state_busy")
        );
        drop(store);
        assert_eq!(
            AuthorizationStateStore::recover(
                &directory.path(),
                &old_hash,
                candidate.hash(),
                candidate.ciphertext(),
                &key,
                &BINDING,
            )
            .err(),
            Some("authorization_state_transition_invalid")
        );
        store = AuthorizationStateStore::commit_rotation(
            &directory.path(),
            &old_hash,
            candidate.hash(),
            candidate.ciphertext(),
            &key,
            &BINDING,
            &archive.path(),
        )
        .unwrap();
        assert_eq!(store.state().revision(), revision);
        assert_eq!(store.state().history().len(), 0);
        assert!(store.state().locked());
        for index in 0..MAX_DECISIONS {
            let permission = PermissionKey([index as u8; 32]);
            assert_eq!(
                store.state().decision(permission),
                old_state.decision(permission)
            );
        }
        assert_eq!(store.state().decision(PermissionKey([0; 32])), Some(false));
        assert_eq!(
            store
                .prepare_permission(PermissionKey([99; 32]), true, &key)
                .err(),
            Some("authorization_decision_capacity")
        );
        assert_eq!(file_identity(&archive.path()), archived_file);
        let installed = file_identity(&directory.path());
        drop(store);
        assert_eq!(
            AuthorizationStateStore::initialize(&directory.path(), &key, &BINDING).err(),
            Some("authorization_state_exists")
        );
        assert_eq!(
            AuthorizationStateStore::load(&directory.path(), &old_hash, &key, &BINDING).err(),
            Some("authorization_state_mismatch")
        );
        store = AuthorizationStateStore::commit_rotation(
            &directory.path(),
            &old_hash,
            candidate.hash(),
            candidate.ciphertext(),
            &key,
            &BINDING,
            &archive.path(),
        )
        .unwrap();
        assert_eq!(file_identity(&directory.path()), installed);
        assert_eq!(file_identity(&archive.path()), archived_file);
        assert_eq!(
            store.prepare_rotation(&key, &unused_archive.path()).err(),
            Some("authorization_rotation_not_ready")
        );
        assert!(!unused_archive.path().exists());
        store.verify_current(&key).unwrap();
        archive.assert_only_target();
    }
    let cumulative = store.state().revision();
    let anchor = store.state().previous_segment_hash();
    let unlock = store.prepare(false, &key).unwrap();
    store.commit(&unlock, &key).unwrap();
    assert_eq!(store.state().revision(), cumulative + 1);
    assert_eq!(store.state().previous_segment_hash(), anchor);
    assert_eq!(store.state().base_revision(), cumulative);
    assert_eq!(store.state().decision(PermissionKey([0; 32])), Some(false));
    assert!(!store.state().locked());
    directory.assert_only_target();
}

#[test]
fn rotation_rejects_missing_wrong_or_busy_archives_and_third_states_before_fresh_recovery() {
    let directory = Directory::new();
    let archived = Directory::new();
    let (key, _, mut store) = directory.initialize();
    fill_segment(&mut store, &key);
    let old_hash = store.expected_hash();
    let old_file = file_identity(&directory.path());
    let candidate = store.prepare_rotation(&key, &archived.path()).unwrap();
    let archived_file = file_identity(&archived.path());
    let held = Target::open(&archived.path(), Role::AuthorizationArchive).unwrap();
    held.lock().unwrap();
    assert_eq!(
        store.prepare_rotation(&key, &archived.path()).err(),
        Some("authorization_archive_busy")
    );
    drop(store);
    let commit = || {
        AuthorizationStateStore::commit_rotation(
            &directory.path(),
            &old_hash,
            candidate.hash(),
            candidate.ciphertext(),
            &key,
            &BINDING,
            &archived.path(),
        )
    };
    assert_eq!(commit().err(), Some("authorization_archive_busy"));
    drop(held);
    fs::remove_file(archived.path()).unwrap();
    assert_eq!(commit().err(), Some("authorization_archive_unavailable"));
    assert!(!archived.path().exists());
    archived.write(b"other authenticated archive cannot be adopted");
    assert_eq!(commit().err(), Some("invalid_authorization_state"));
    archived.write(&archived_file.4);
    fs::set_permissions(archived.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(commit().err(), Some("authorization_archive_permissions"));
    fs::set_permissions(archived.path(), Permissions::from_mode(0o600)).unwrap();
    let wrong_key = AuthorizationKey::new(Zeroizing::new([72; 32]));
    for (selected_key, binding) in [(&wrong_key, BINDING), (&key, [24; 32])] {
        assert_eq!(
            AuthorizationStateStore::commit_rotation(
                &directory.path(),
                &old_hash,
                candidate.hash(),
                candidate.ciphertext(),
                selected_key,
                &binding,
                &archived.path(),
            )
            .err(),
            Some("authorization_state_integrity")
        );
    }
    assert_eq!(file_identity(&directory.path()), old_file);
    let confirmed_archive = file_identity(&archived.path());
    let mut third = candidate.state.clone();
    third.history.push(AuthorizationDecision::Locked);
    third.previous_hash = decode_hash(candidate.hash()).unwrap();
    let third = seal(third, &key, &BINDING).unwrap();
    directory.write(third.ciphertext().as_bytes());
    let third_file = file_identity(&directory.path());
    assert_eq!(commit().err(), Some("authorization_state_mismatch"));
    assert_eq!(file_identity(&directory.path()), third_file);
    directory.write(&old_file.4);
    let recovered = commit().unwrap();
    assert_eq!(recovered.state().revision(), 257);
    drop(recovered);
    let installed = file_identity(&directory.path());
    // The already-installed branch still requires the old archive. It cannot
    // turn a missing audit segment into an acknowledged completed rotation.
    fs::remove_file(archived.path()).unwrap();
    assert_eq!(commit().err(), Some("authorization_archive_unavailable"));
    assert_eq!(file_identity(&directory.path()), installed);
    archived.write(&confirmed_archive.4);
    let restored_archive = file_identity(&archived.path());
    let confirmed = commit().unwrap();
    assert_eq!(confirmed.state().revision(), 257);
    assert_eq!(file_identity(&directory.path()), installed);
    assert_eq!(file_identity(&archived.path()), restored_archive);
    directory.assert_only_target();
    archived.assert_only_target();
}

#[test]
fn rotation_requires_the_exact_full_predecessor_baseline_in_old_and_new_branches() {
    let directory = Directory::new();
    let archived = Directory::new();
    let (key, _, mut store) = directory.initialize();
    fill_segment(&mut store, &key);
    let old_hash = store.expected_hash();
    let old_file = file_identity(&directory.path());
    let candidate = store.prepare_rotation(&key, &archived.path()).unwrap();
    let archive_file = file_identity(&archived.path());
    drop(store);
    let mut invalid = Vec::new();
    let mut state = candidate.state.clone();
    state.baseline_locked = !state.baseline_locked;
    invalid.push(state);
    let mut state = candidate.state.clone();
    state.baseline_decisions[0].1 = !state.baseline_decisions[0].1;
    invalid.push(state);
    let mut state = candidate.state.clone();
    state.baseline_decisions.swap(0, 1);
    invalid.push(state);
    let mut state = candidate.state.clone();
    state.baseline_decisions.pop();
    invalid.push(state);
    let mut state = candidate.state.clone();
    state.base_revision += MAX_HISTORY_ENTRIES as u64;
    invalid.push(state);
    let mut state = candidate.state.clone();
    state.previous_hash = [81; 32];
    state.previous_segment_hash = [81; 32];
    invalid.push(state);
    let mut state = candidate.state.clone();
    state.history.push(AuthorizationDecision::Locked);
    invalid.push(state);
    for state in invalid {
        let illicit = seal(state, &key, &BINDING).unwrap();
        let commit = || {
            AuthorizationStateStore::commit_rotation(
                &directory.path(),
                &old_hash,
                illicit.hash(),
                illicit.ciphertext(),
                &key,
                &BINDING,
                &archived.path(),
            )
        };
        let unchanged = file_identity(&directory.path());
        assert_eq!(
            commit().err(),
            Some("authorization_state_transition_invalid")
        );
        assert_eq!(file_identity(&directory.path()), unchanged);
        directory.write(illicit.ciphertext().as_bytes());
        let installed = file_identity(&directory.path());
        assert_eq!(
            commit().err(),
            Some("authorization_state_transition_invalid")
        );
        assert_eq!(file_identity(&directory.path()), installed);
        assert_eq!(file_identity(&archived.path()), archive_file);
        directory.write(&old_file.4);
    }
    let mut store = AuthorizationStateStore::commit_rotation(
        &directory.path(),
        &old_hash,
        candidate.hash(),
        candidate.ciphertext(),
        &key,
        &BINDING,
        &archived.path(),
    )
    .unwrap();
    let ordinary = store
        .prepare_permission(PermissionKey([0; 32]), true, &key)
        .unwrap();
    let mut altered = ordinary.state.clone();
    altered.baseline_decisions[0].1 = !altered.baseline_decisions[0].1;
    let illicit = seal(altered, &key, &BINDING).unwrap();
    let unchanged = file_identity(&directory.path());
    assert_eq!(
        store.commit(&illicit, &key),
        Err("authorization_state_transition_invalid")
    );
    assert_eq!(file_identity(&directory.path()), unchanged);
    store.commit(&ordinary, &key).unwrap();
    assert_eq!(store.state().base_revision(), 257);
    assert_eq!(store.state().revision(), 258);
    assert_eq!(store.state().previous_segment_hash(), old_hash);
    assert_eq!(file_identity(&archived.path()), archive_file);
    directory.assert_only_target();
    archived.assert_only_target();
}

#[test]
fn cumulative_revision_capacity_is_explicit_and_never_wraps_or_writes() {
    let directory = Directory::new();
    let (key, _, store) = directory.initialize();
    drop(store);
    let state = AuthorizationState {
        previous_hash: [19; 32],
        base_revision: u64::MAX - 254,
        previous_segment_hash: [18; 32],
        baseline_locked: true,
        baseline_decisions: Vec::new(),
        history: vec![AuthorizationDecision::Locked; 254],
    };
    let candidate = seal(state, &key, &BINDING).unwrap();
    directory.write(candidate.ciphertext().as_bytes());
    let original = file_identity(&directory.path());
    let store =
        AuthorizationStateStore::load(&directory.path(), candidate.hash(), &key, &BINDING).unwrap();
    assert_eq!(store.state().revision(), u64::MAX);
    assert_eq!(
        store.prepare(false, &key).err(),
        Some("authorization_revision_capacity")
    );
    assert_eq!(file_identity(&directory.path()), original);
    let mut impossible = store.state().clone();
    impossible.history.push(AuthorizationDecision::Unlocked);
    assert_eq!(
        seal(impossible, &key, &BINDING).err(),
        Some("authorization_revision_capacity")
    );
    drop(store);
    // Authenticate an overflowing encoded candidate too: parsing must reject
    // it before exposing a revision or allowing initialization/recovery.
    let mut plaintext = [0; PLAINTEXT_BYTES];
    plaintext[0] = 1;
    plaintext[2..4].copy_from_slice(&255u16.to_be_bytes());
    plaintext[4..36].fill(19);
    plaintext[36..44].copy_from_slice(&(u64::MAX - 254).to_be_bytes());
    plaintext[44..76].fill(18);
    let ciphertext = encrypted_plaintext(&key, DOMAIN, &mut plaintext);
    directory.write(ciphertext.as_bytes());
    assert_eq!(
        AuthorizationStateStore::load(
            &directory.path(),
            &encode_hex(&hash(&ciphertext)),
            &key,
            &BINDING,
        )
        .err(),
        Some("authorization_revision_capacity")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), ciphertext.as_bytes());
    directory.assert_only_target();
}

#[test]
fn authenticated_noncanonical_rotated_fields_reject_before_the_exact_segment_reopens() {
    let directory = Directory::new();
    let archived = Directory::new();
    let (key, _, mut store) = directory.initialize();
    fill_segment(&mut store, &key);
    let old_hash = store.expected_hash();
    let candidate = store.prepare_rotation(&key, &archived.path()).unwrap();
    drop(store);
    let rotated = AuthorizationStateStore::commit_rotation(
        &directory.path(),
        &old_hash,
        candidate.hash(),
        candidate.ciphertext(),
        &key,
        &BINDING,
        &archived.path(),
    )
    .unwrap();
    drop(rotated);
    let archived_file = file_identity(&archived.path());
    let envelope = parse_hex::<ENVELOPE_BYTES>(candidate.ciphertext()).unwrap();
    let mut buffer = Zeroizing::new([0; PLAINTEXT_BYTES + 16]);
    let valid: [u8; PLAINTEXT_BYTES] = key
        .open_payload(DOMAIN, &BINDING, &envelope, &mut *buffer)
        .unwrap()
        .try_into()
        .unwrap();
    let mut invalid = Vec::new();
    for (label, offset, byte) in [
        ("baseline lock", 76, 2),
        ("baseline count", 77, 17),
        ("unreferenced dictionary", 77, 15),
        ("reserved header", 78, 1),
        ("baseline choice", BASELINE_OFFSET, 2),
        ("empty segment history", HISTORY_OFFSET, 1),
        ("reserved suffix", PLAINTEXT_BYTES - 1, 1),
    ] {
        let mut bytes = valid;
        bytes[offset] = byte;
        invalid.push((label, bytes));
    }
    let mut bytes = valid;
    bytes[36..44].fill(0);
    invalid.push(("zero base revision", bytes));
    let mut bytes = valid;
    bytes[36..44].copy_from_slice(&258u64.to_be_bytes());
    invalid.push(("incomplete predecessor revision", bytes));
    let mut bytes = valid;
    bytes[44..76].fill(0);
    invalid.push(("missing segment anchor", bytes));
    let mut bytes = valid;
    bytes[4..36].fill(81);
    invalid.push(("empty segment predecessor", bytes));
    let mut bytes = valid;
    bytes[DICTIONARY_OFFSET + 32..DICTIONARY_OFFSET + 64]
        .copy_from_slice(&valid[DICTIONARY_OFFSET..DICTIONARY_OFFSET + 32]);
    invalid.push(("duplicate baseline key", bytes));
    for (label, mut bytes) in invalid {
        let ciphertext = encrypted_plaintext(&key, DOMAIN, &mut bytes);
        directory.write(ciphertext.as_bytes());
        let unchanged = file_identity(&directory.path());
        assert_eq!(
            AuthorizationStateStore::load(
                &directory.path(),
                &encode_hex(&hash(&ciphertext)),
                &key,
                &BINDING,
            )
            .err(),
            Some("invalid_authorization_state"),
            "{label}",
        );
        assert_eq!(file_identity(&directory.path()), unchanged);
        assert_eq!(file_identity(&archived.path()), archived_file);
    }
    directory.write(candidate.ciphertext().as_bytes());
    let mut reopened =
        AuthorizationStateStore::load(&directory.path(), candidate.hash(), &key, &BINDING).unwrap();
    reopened.verify_current(&key).unwrap();
    assert_eq!(reopened.state().base_revision(), 257);
    assert_eq!(reopened.state().revision(), 257);
    assert_eq!(reopened.state().previous_segment_hash(), old_hash);
    assert_eq!(
        reopened.state().decision(PermissionKey([0; 32])),
        Some(false)
    );
    assert!(reopened.state().locked());
    assert!(reopened.state().history().is_empty());
    assert_eq!(file_identity(&archived.path()), archived_file);
    directory.assert_only_target();
    archived.assert_only_target();
}
