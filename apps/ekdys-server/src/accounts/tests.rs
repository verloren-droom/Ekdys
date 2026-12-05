use super::*;
mod current;
mod remote;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::{
    cell::Cell,
    fs::{self, DirBuilder, Permissions},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) struct Directory(PathBuf);
impl Directory {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ekdys-accounts-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    pub(super) fn path(&self) -> PathBuf {
        self.0.join("accounts.enc")
    }
    fn only_record(&self) {
        assert_eq!(fs::read_dir(&self.0).unwrap().count(), 1);
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn key() -> AccountKey {
    AccountKey::new(Zeroizing::new([13; 32])).unwrap()
}
fn plan(hash: Option<&str>) -> AdministratorPlan {
    AdministratorPlan::new(&"a".repeat(64), hash).unwrap()
}

fn signer() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap()
}
fn recovery() -> RecoveryKey {
    RecoveryKey::new(&encode_hex(signer().public_key().as_ref())).unwrap()
}
fn enrollment_proof() -> [u8; 64] {
    let mut message = ENROLLMENT_DOMAIN.to_vec();
    message.extend_from_slice(&[0xaa; 32]);
    message.extend_from_slice(signer().public_key().as_ref());
    signer().sign(&message).as_ref().try_into().unwrap()
}

#[test]
fn initialization_control_is_rechecked_after_candidate_sync_before_publication() {
    let directory = Directory::new();
    let checked_candidate = Cell::new(false);
    let result = plan(None).initialize(
        &directory.path(),
        key(),
        recovery(),
        &enrollment_proof(),
        &|| {
            if fs::read_dir(&directory.0).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .as_encoded_bytes()
                    .ends_with(b".pending")
            }) {
                assert!(!directory.path().exists());
                checked_candidate.set(true);
                return Err("account_cancelled");
            }
            Ok(())
        },
    );
    assert_eq!(result.err(), Some("account_cancelled"));
    assert!(checked_candidate.get());
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
    let administrator = plan(None)
        .initialize(
            &directory.path(),
            key(),
            recovery(),
            &enrollment_proof(),
            &|| Ok(()),
        )
        .unwrap()
        .deliver(std::io::sink())
        .unwrap();
    assert_eq!(
        record_hash(&fs::read_to_string(directory.path()).unwrap()),
        administrator.record_hash()
    );
    directory.only_record();
}

#[test]
fn initialize_restart_refuse_corruption_and_recover_without_changing_record() {
    let directory = Directory::new();
    let mut delivered = Zeroizing::new(Vec::new());
    let administrator = plan(None)
        .initialize(
            &directory.path(),
            key(),
            recovery(),
            &enrollment_proof(),
            &|| Ok(()),
        )
        .unwrap()
        .deliver(&mut *delivered)
        .unwrap();
    let delivery: serde_json::Value = serde_json::from_slice(&delivered).unwrap();
    let password = delivery["password"].as_str().unwrap();
    assert_eq!(password.len(), 64);
    assert!(parse_hex::<32>(password).is_some());
    assert_eq!(delivery["name"], "admin");
    assert_eq!(administrator.id().len(), 37);
    let original = fs::read_to_string(directory.path()).unwrap();
    assert_eq!(original.len(), CIPHERTEXT_CHARS);
    assert!(!original.contains(password));
    assert!(!original.contains(administrator.id()));
    assert_eq!(
        fs::metadata(directory.path()).unwrap().mode() & 0o777,
        0o600
    );
    let selected = plan(Some(administrator.record_hash()));
    assert_eq!(
        selected
            .verify(&directory.path(), key(), password, &|| Ok(()))
            .unwrap()
            .id(),
        administrator.id()
    );
    assert_eq!(
        selected
            .verify(&directory.path(), key(), "wrong", &|| Ok(()))
            .err(),
        Some("account_unauthorized")
    );
    assert_eq!(
        plan(None)
            .initialize(
                &directory.path(),
                key(),
                recovery(),
                &enrollment_proof(),
                &|| Ok(())
            )
            .err(),
        Some("account_exists")
    );
    assert_eq!(
        selected
            .verify(
                &directory.path(),
                AccountKey::new(Zeroizing::new([14; 32])).unwrap(),
                password,
                &|| Ok(())
            )
            .err(),
        Some("account_integrity")
    );
    let wrong_deployment =
        AdministratorPlan::new(&"b".repeat(64), Some(administrator.record_hash())).unwrap();
    assert_eq!(
        wrong_deployment
            .verify(&directory.path(), key(), password, &|| Ok(()))
            .err(),
        Some("account_integrity")
    );
    assert_eq!(
        plan(Some(&"0".repeat(64)))
            .verify(&directory.path(), key(), password, &|| Ok(()))
            .err(),
        Some("account_hash_mismatch")
    );
    let mut damaged = original.clone().into_bytes();
    damaged[10] = if damaged[10] == b'a' { b'b' } else { b'a' };
    fs::write(directory.path(), &damaged).unwrap();
    let damaged = String::from_utf8(damaged).unwrap();
    assert_eq!(
        plan(Some(&record_hash(&damaged)))
            .verify(&directory.path(), key(), password, &|| Ok(()))
            .err(),
        Some("account_integrity")
    );
    let envelope: [u8; ENVELOPE_BYTES] = parse_hex(&original).unwrap();
    let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES + 16]);
    key()
        .0
        .open_payload(DOMAIN, &selected.deployment, &envelope, &mut *plaintext)
        .unwrap();
    plaintext[1] = 2;
    let mut unsupported = [0; ENVELOPE_BYTES];
    key()
        .0
        .seal_payload(
            DOMAIN,
            &selected.deployment,
            &mut plaintext[..PLAINTEXT_BYTES],
            &mut unsupported,
        )
        .unwrap();
    let unsupported = encode_hex(&unsupported);
    fs::write(directory.path(), &unsupported).unwrap();
    assert_eq!(
        plan(Some(&record_hash(&unsupported)))
            .verify(&directory.path(), key(), password, &|| Ok(()))
            .err(),
        Some("account_invalid_record")
    );
    fs::write(directory.path(), &original).unwrap();
    fs::set_permissions(directory.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        selected
            .verify(&directory.path(), key(), password, &|| Ok(()))
            .err(),
        Some("account_permissions")
    );
    fs::set_permissions(directory.path(), Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        selected
            .verify(&directory.path(), key(), password, &|| Ok(()))
            .unwrap()
            .id(),
        administrator.id()
    );
    assert_eq!(fs::read_to_string(directory.path()).unwrap(), original);
    local_session_rejects_bad_login_and_final_cancel_cannot_be_reversed(&directory, &delivery);
    recovery_authority_requires_both_bound_signatures_and_preserves_password(&directory, &delivery);
    directory.only_record();
}

#[test]
fn deadline_delivery_loss_and_directory_lease_never_reinitialize_or_publish_early() {
    let directory = Directory::new();
    let count = Cell::new(0);
    let stop_before_publish = || {
        count.set(count.get() + 1);
        if count.get() == 3 {
            Err("account_deadline")
        } else {
            Ok(())
        }
    };
    assert_eq!(
        plan(None)
            .initialize(
                &directory.path(),
                key(),
                recovery(),
                &enrollment_proof(),
                &stop_before_publish
            )
            .err(),
        Some("account_deadline")
    );
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
    let target = Target::open(&directory.path(), Role::Accounts).unwrap();
    target.lock().unwrap();
    assert_eq!(
        plan(None)
            .initialize(
                &directory.path(),
                key(),
                recovery(),
                &enrollment_proof(),
                &|| Ok(())
            )
            .err(),
        Some("account_busy")
    );
    drop(target);
    let stop_after_publish = || {
        if directory.path().exists() {
            Err("account_deadline")
        } else {
            Ok(())
        }
    };
    assert_eq!(
        plan(None)
            .initialize(
                &directory.path(),
                key(),
                recovery(),
                &enrollment_proof(),
                &stop_after_publish
            )
            .err(),
        Some("account_delivery_unknown")
    );
    directory.only_record();
    let original = fs::read(directory.path()).unwrap();
    assert_eq!(
        plan(None)
            .initialize(
                &directory.path(),
                key(),
                recovery(),
                &enrollment_proof(),
                &|| Ok(())
            )
            .err(),
        Some("account_exists")
    );
    assert_eq!(original, fs::read(directory.path()).unwrap());
    let other = Directory::new();
    struct Closed;
    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    assert_eq!(
        plan(None)
            .initialize(
                &other.path(),
                key(),
                recovery(),
                &enrollment_proof(),
                &|| Ok(())
            )
            .unwrap()
            .deliver(Closed)
            .err(),
        Some("account_delivery_unknown")
    );
    other.only_record();
    assert_eq!(
        plan(None)
            .initialize(
                &other.path(),
                key(),
                recovery(),
                &enrollment_proof(),
                &|| Ok(())
            )
            .err(),
        Some("account_exists")
    );
}

fn initialized(directory: &Directory) -> serde_json::Value {
    let mut delivery = Zeroizing::new(Vec::new());
    plan(None)
        .initialize(
            &directory.path(),
            key(),
            recovery(),
            &enrollment_proof(),
            &|| Ok(()),
        )
        .unwrap()
        .deliver(&mut *delivery)
        .unwrap();
    serde_json::from_slice(&delivery).unwrap()
}
fn proposal(
    directory: &Directory,
    current: &serde_json::Value,
    password: Option<&str>,
) -> (AdministratorChange, serde_json::Value) {
    let mut delivery = Zeroizing::new(Vec::new());
    let change = plan(current["recordHash"].as_str())
        .prepare_change(&directory.path(), key(), password, &|| Ok(()))
        .unwrap()
        .deliver(&mut *delivery)
        .unwrap();
    (change, serde_json::from_slice(&delivery).unwrap())
}
fn acknowledge(delivery: &serde_json::Value) -> [u8; 32] {
    parse_hex(delivery["recordHash"].as_str().unwrap()).unwrap()
}
fn recovery_signature(delivery: &serde_json::Value) -> [u8; 64] {
    let message = delivery["recoveryMessage"].as_str().unwrap();
    let message: Vec<_> = message
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|bytes| u8::from_str_radix(std::str::from_utf8(bytes).unwrap(), 16).unwrap())
        .collect();
    signer().sign(&message).as_ref().try_into().unwrap()
}

#[test]
fn rotate_and_independently_recover_preserve_identity_and_revoke_selected_old_password() {
    let directory = Directory::new();
    let original = initialized(&directory);
    let password = original["password"].as_str().unwrap();
    let selected = plan(original["recordHash"].as_str());
    let before = fs::read(directory.path()).unwrap();
    assert_eq!(
        selected
            .prepare_change(&directory.path(), key(), Some("wrong"), &|| Ok(()))
            .err(),
        Some("account_unauthorized")
    );
    let (change, candidate) = proposal(&directory, &original, Some(password));
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    assert_eq!(candidate["id"], original["id"]);
    assert_eq!(candidate["credentialRevision"], 2);
    assert_eq!(candidate["previousRecordHash"], original["recordHash"]);
    assert!(candidate["recoveryMessage"].is_null());
    assert_eq!(
        selected
            .verify(&directory.path(), key(), password, &|| Ok(()))
            .err(),
        Some("account_busy")
    );
    assert_eq!(
        change.commit(&[0; 32], None, &|| Ok(())).err(),
        Some("account_confirmation_invalid")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    let (change, rotated) = proposal(&directory, &original, Some(password));
    let receipt = change
        .commit(&acknowledge(&rotated), None, &|| Ok(()))
        .unwrap();
    assert_eq!(receipt.id(), original["id"].as_str().unwrap());
    let new_selection = plan(rotated["recordHash"].as_str());
    assert_eq!(
        new_selection
            .verify(&directory.path(), key(), password, &|| Ok(()))
            .err(),
        Some("account_unauthorized")
    );
    assert_eq!(
        selected
            .verify(&directory.path(), key(), password, &|| Ok(()))
            .err(),
        Some("account_hash_mismatch")
    );
    new_selection
        .verify(
            &directory.path(),
            key(),
            rotated["password"].as_str().unwrap(),
            &|| Ok(()),
        )
        .unwrap();
    let rotated_file = fs::read(directory.path()).unwrap();
    let (change, candidate) = proposal(&directory, &rotated, None);
    let stale_signature = recovery_signature(&candidate);
    assert_eq!(
        change
            .commit(&acknowledge(&candidate), None, &|| Ok(()))
            .err(),
        Some("account_confirmation_invalid")
    );
    let (change, candidate) = proposal(&directory, &rotated, None);
    assert_eq!(
        change
            .commit(&acknowledge(&candidate), Some(&stale_signature), &|| Ok(()))
            .err(),
        Some("account_recovery_unauthorized")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), rotated_file);
    let (change, recovered) = proposal(&directory, &rotated, None);
    assert_eq!(recovered["credentialRevision"], 3);
    change
        .commit(
            &acknowledge(&recovered),
            Some(&recovery_signature(&recovered)),
            &|| Ok(()),
        )
        .unwrap();
    let recovered_selection = plan(recovered["recordHash"].as_str());
    let administrator = recovered_selection
        .verify(
            &directory.path(),
            key(),
            recovered["password"].as_str().unwrap(),
            &|| Ok(()),
        )
        .unwrap();
    assert_eq!(administrator.id(), original["id"].as_str().unwrap());
    assert_eq!(
        recovered_selection
            .verify(
                &directory.path(),
                key(),
                rotated["password"].as_str().unwrap(),
                &|| Ok(())
            )
            .err(),
        Some("account_unauthorized")
    );
    directory.only_record();
}

#[test]
fn abandoned_proposals_final_source_deadline_and_unknown_commit_are_reconciled() {
    let directory = Directory::new();
    let original = initialized(&directory);
    let before = fs::read(directory.path()).unwrap();
    let selected = plan(original["recordHash"].as_str());
    let prepared = selected
        .prepare_change(&directory.path(), key(), None, &|| Ok(()))
        .unwrap();
    struct Closed;
    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    assert_eq!(
        prepared.deliver(Closed).err(),
        Some("account_proposal_failed")
    );
    let (change, _) = proposal(&directory, &original, None);
    drop(change);
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    let (change, candidate) = proposal(&directory, &original, None);
    let calls = Cell::new(0);
    let expired_after_prepare = || {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            Err("account_deadline")
        } else {
            Ok(())
        }
    };
    assert_eq!(
        change
            .commit(
                &acknowledge(&candidate),
                Some(&recovery_signature(&candidate)),
                &expired_after_prepare
            )
            .err(),
        Some("account_deadline")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    directory.only_record();
    let (change, candidate) = proposal(&directory, &original, None);
    let replaced = directory.0.join("replaced");
    fs::write(&replaced, &before).unwrap();
    fs::set_permissions(&replaced, Permissions::from_mode(0o600)).unwrap();
    fs::rename(&replaced, directory.path()).unwrap();
    assert_eq!(
        change
            .commit(
                &acknowledge(&candidate),
                Some(&recovery_signature(&candidate)),
                &|| Ok(())
            )
            .err(),
        Some("account_source_changed")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    directory.only_record();
    let (change, candidate) = proposal(&directory, &original, None);
    let calls = Cell::new(0);
    let expired_after_commit = || {
        calls.set(calls.get() + 1);
        if calls.get() == 4 {
            Err("account_deadline")
        } else {
            Ok(())
        }
    };
    assert_eq!(
        change
            .commit(
                &acknowledge(&candidate),
                Some(&recovery_signature(&candidate)),
                &expired_after_commit
            )
            .err(),
        Some("account_delivery_unknown")
    );
    assert_eq!(
        selected
            .verify(
                &directory.path(),
                key(),
                original["password"].as_str().unwrap(),
                &|| Ok(())
            )
            .err(),
        Some("account_hash_mismatch")
    );
    plan(candidate["recordHash"].as_str())
        .verify(
            &directory.path(),
            key(),
            candidate["password"].as_str().unwrap(),
            &|| Ok(()),
        )
        .unwrap();
    directory.only_record();
}

#[test]
fn enrollment_format_and_revision_exhaustion_never_create_or_overwrite() {
    let directory = Directory::new();
    assert_eq!(
        RecoveryKey::new(&"0".repeat(64))
            .err()
            .map(|e| e.to_string()),
        Some("account_recovery_key_invalid".into())
    );
    assert_eq!(
        plan(None)
            .initialize(&directory.path(), key(), recovery(), &[0; 64], &|| Ok(()))
            .err(),
        Some("account_recovery_unauthorized")
    );
    assert!(!directory.path().exists());
    let original = initialized(&directory);
    let selection = plan(original["recordHash"].as_str());
    let file = fs::read_to_string(directory.path()).unwrap();
    let envelope = parse_hex::<ENVELOPE_BYTES>(&file).unwrap();
    let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES + 16]);
    key()
        .0
        .open_payload(DOMAIN, &selection.deployment, &envelope, &mut *plaintext)
        .unwrap();
    plaintext[REVISION].copy_from_slice(&u64::MAX.to_be_bytes());
    let exhausted = seal(&key(), &selection.deployment, &mut *plaintext).unwrap();
    fs::write(directory.path(), &exhausted).unwrap();
    let selected = plan(Some(&record_hash(&exhausted)));
    assert_eq!(
        selected
            .prepare_change(&directory.path(), key(), None, &|| Ok(()))
            .err(),
        Some("account_revision_exhausted")
    );
    assert_eq!(fs::read_to_string(directory.path()).unwrap(), exhausted);
    directory.only_record();
}

fn local_session_rejects_bad_login_and_final_cancel_cannot_be_reversed(
    directory: &Directory,
    original: &serde_json::Value,
) {
    let password = original["password"].as_str().unwrap();
    let selected = || plan(original["recordHash"].as_str());
    assert_eq!(
        selected()
            .login(
                &directory.path(),
                key(),
                "wrong",
                std::time::Instant::now(),
                &|| Ok(()),
            )
            .err(),
        Some("account_unauthorized")
    );
    assert_eq!(
        selected()
            .login(
                &directory.path(),
                key(),
                password,
                std::time::Instant::now() - ADMINISTRATOR_SESSION_TTL,
                &|| Ok(()),
            )
            .err(),
        Some("account_session_expired")
    );
    let mut session = selected()
        .login(
            &directory.path(),
            key(),
            password,
            std::time::Instant::now(),
            &|| Ok(()),
        )
        .unwrap();
    // Trigger cancellation on actual delivery, independent of how many current
    // checks the original session performs before reaching the writer.
    struct Delivered<'a> {
        bytes: &'a mut Vec<u8>,
        flushed: &'a Cell<bool>,
    }
    impl Write for Delivered<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.flushed.set(true);
            Ok(())
        }
    }
    let flushed = Cell::new(false);
    let final_cancel = || {
        if flushed.get() {
            Err("account_cancelled")
        } else {
            Ok(())
        }
    };
    let mut output = Vec::new();
    assert_eq!(
        session
            .whoami(
                Delivered {
                    bytes: &mut output,
                    flushed: &flushed
                },
                &final_cancel
            )
            .err(),
        Some("account_cancelled")
    );
    let identity: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(identity["id"], original["id"]);
    assert!(identity.get("password").is_none());
    assert_eq!(
        session.whoami(Vec::new(), &|| Ok(())).err(),
        Some("account_session_closed")
    );
    session.logout();
    let mut failed = selected()
        .login(
            &directory.path(),
            key(),
            password,
            std::time::Instant::now(),
            &|| Ok(()),
        )
        .unwrap();
    let delivered = Cell::new(false);
    let observed = Cell::new(false);
    let check = || {
        if delivered.get() {
            observed.set(true);
            Err("account_cancelled")
        } else {
            Ok(())
        }
    };
    assert_eq!(
        failed.with_current(&check, |_, _, _| {
            delivered.set(true);
            Err::<(), _>("user_activation_unknown")
        }),
        Err("user_activation_unknown")
    );
    assert!(observed.get());
    assert_eq!(
        failed.whoami(std::io::sink(), &|| Ok(())),
        Err("account_session_closed")
    );
    // Error completion explicitly releases the lease for a legitimate new owner.
    let reopened = selected()
        .login(
            &directory.path(),
            key(),
            password,
            std::time::Instant::now(),
            &|| Ok(()),
        )
        .unwrap();
    reopened.logout();
    directory.only_record();
}

#[test]
fn session_recovery_rotation_rejects_closed_cancelled_or_replaced_sources_then_recovers() {
    let directory = Directory::new();
    let original = initialized(&directory);
    let before = fs::read(directory.path()).unwrap();
    let replacement = Ed25519KeyPair::from_seed_unchecked(&[19; 32]).unwrap();
    let replacement_key =
        || RecoveryKey::new(&encode_hex(replacement.public_key().as_ref())).unwrap();
    let login = || {
        plan(original["recordHash"].as_str())
            .login(
                &directory.path(),
                key(),
                original["password"].as_str().unwrap(),
                std::time::Instant::now(),
                &|| Ok(()),
            )
            .unwrap()
    };
    let mut closed = login();
    assert_eq!(
        closed.whoami(Vec::new(), &|| Err("account_cancelled")),
        Err("account_cancelled")
    );
    assert_eq!(
        closed
            .prepare_recovery_rotation(replacement_key(), &|| Ok(()))
            .err(),
        Some("account_session_closed")
    );
    assert_eq!(
        login()
            .prepare_recovery_rotation(replacement_key(), &|| Err("account_cancelled"))
            .err(),
        Some("account_cancelled")
    );
    let old = login();
    let replaced = directory.0.join("replacement");
    fs::write(&replaced, &before).unwrap();
    fs::set_permissions(&replaced, Permissions::from_mode(0o600)).unwrap();
    fs::rename(&replaced, directory.path()).unwrap();
    assert_eq!(
        old.prepare_recovery_rotation(replacement_key(), &|| Ok(()))
            .err(),
        Some("account_session_revoked")
    );
    let prepared = login()
        .prepare_recovery_rotation(replacement_key(), &|| Ok(()))
        .unwrap();
    let mut encoded = Vec::new();
    let candidate = prepared.deliver(&mut encoded).unwrap();
    let proposal: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    assert!(proposal["password"].is_null());
    let message: Vec<u8> = proposal["recoveryMessage"]
        .as_str()
        .unwrap()
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    candidate
        .commit_recovery_rotation(
            &acknowledge(&proposal),
            signer().sign(&message).as_ref().try_into().unwrap(),
            replacement.sign(&message).as_ref().try_into().unwrap(),
            &|| Ok(()),
        )
        .unwrap();
    let mut current = plan(proposal["recordHash"].as_str())
        .login(
            &directory.path(),
            key(),
            original["password"].as_str().unwrap(),
            std::time::Instant::now(),
            &|| Ok(()),
        )
        .unwrap();
    current.whoami(Vec::new(), &|| Ok(())).unwrap();
    current.logout();
    directory.only_record();
}

fn recovery_authority_requires_both_bound_signatures_and_preserves_password(
    directory: &Directory,
    original: &serde_json::Value,
) {
    let selected = plan(original["recordHash"].as_str());
    let replacement = Ed25519KeyPair::from_seed_unchecked(&[19; 32]).unwrap();
    let replacement_key =
        || RecoveryKey::new(&encode_hex(replacement.public_key().as_ref())).unwrap();
    let before = fs::read(directory.path()).unwrap();
    assert_eq!(
        selected
            .prepare_recovery_rotation(&directory.path(), key(), recovery(), &|| Ok(()))
            .err(),
        Some("account_recovery_unchanged")
    );
    let original_loaded = selected
        .load(&directory.path(), &key(), &|| Ok(()))
        .unwrap();
    let original_plaintext = original_loaded.plaintext.clone();
    drop(original_loaded);
    let mut previous_signatures = None;
    for scenario in 0..8 {
        let prepared = selected
            .prepare_recovery_rotation(&directory.path(), key(), replacement_key(), &|| Ok(()))
            .unwrap();
        let mut encoded = Vec::new();
        let candidate = prepared.deliver(&mut encoded).unwrap();
        let proposal: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        assert!(proposal["password"].is_null());
        assert_eq!(proposal["id"], original["id"]);
        assert_eq!(proposal["credentialRevision"], 2);
        let raw = proposal["recoveryMessage"].as_str().unwrap();
        let message: Vec<u8> = raw
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| u8::from_str_radix(std::str::from_utf8(bytes).unwrap(), 16).unwrap())
            .collect();
        let domain = b"Ekdys administrator recovery authority rotation\0\x01";
        assert_eq!(&message[..domain.len()], domain);
        assert_eq!(&message[domain.len()..domain.len() + 32], &[0xaa; 32]);
        assert_eq!(
            &message[domain.len() + 32..domain.len() + 48],
            &original_plaintext[ID]
        );
        assert_eq!(
            &message[domain.len() + 48..domain.len() + 80],
            &parse_hex::<32>(original["recordHash"].as_str().unwrap()).unwrap()
        );
        assert_eq!(
            &message[domain.len() + 80..domain.len() + 112],
            &acknowledge(&proposal)
        );
        assert_eq!(
            &message[domain.len() + 112..domain.len() + 144],
            signer().public_key().as_ref()
        );
        assert_eq!(
            &message[domain.len() + 144..],
            replacement.public_key().as_ref()
        );
        let old_signature: [u8; 64] = signer().sign(&message).as_ref().try_into().unwrap();
        let new_signature: [u8; 64] = replacement.sign(&message).as_ref().try_into().unwrap();
        let hash = acknowledge(&proposal);
        if scenario == 7 {
            let administrator = candidate
                .commit_recovery_rotation(&hash, &old_signature, &new_signature, &|| Ok(()))
                .unwrap();
            let current = plan(Some(administrator.record_hash()))
                .load(&directory.path(), &key(), &|| Ok(()))
                .unwrap();
            assert_eq!(
                &current.plaintext[SALT.start..VERIFIER.end],
                &original_plaintext[SALT.start..VERIFIER.end]
            );
            assert_eq!(
                &current.plaintext[RECOVERY],
                replacement.public_key().as_ref()
            );
            assert_eq!(revision(&*current.plaintext), 2);
            break;
        }
        let result = match scenario {
            0 => candidate.commit(&hash, Some(&old_signature), &|| Ok(())),
            1 => candidate.commit_recovery_rotation(&hash, &[0; 64], &new_signature, &|| Ok(())),
            2 => candidate.commit_recovery_rotation(&hash, &old_signature, &[0; 64], &|| Ok(())),
            3 => candidate.commit_recovery_rotation(
                &[0; 32],
                &old_signature,
                &new_signature,
                &|| Ok(()),
            ),
            4 => {
                let (old, new) = previous_signatures.as_ref().unwrap();
                candidate.commit_recovery_rotation(&hash, old, new, &|| Ok(()))
            }
            5 => candidate.commit_recovery_rotation(&hash, &old_signature, &new_signature, &|| {
                Err("account_cancelled")
            }),
            _ => {
                let calls = Cell::new(0);
                candidate.commit_recovery_rotation(&hash, &old_signature, &new_signature, &|| {
                    calls.set(calls.get() + 1);
                    if calls.get() == 2 {
                        // Change source during final pre-rename validation.
                        fs::write(directory.path(), "0".repeat(CIPHERTEXT_CHARS)).unwrap();
                    }
                    Ok(())
                })
            }
        };
        assert_eq!(
            result.err(),
            Some(match scenario {
                0 | 3 => "account_confirmation_invalid",
                5 => "account_cancelled",
                6 => "account_source_changed",
                _ => "account_recovery_unauthorized",
            })
        );
        if scenario == 6 {
            assert_eq!(
                fs::read(directory.path()).unwrap(),
                vec![b'0'; CIPHERTEXT_CHARS]
            );
            fs::write(directory.path(), &before).unwrap();
        }
        assert_eq!(fs::read(directory.path()).unwrap(), before);
        previous_signatures = Some((old_signature, new_signature));
        directory.only_record();
    }
    directory.only_record();
}

#[test]
fn administrator_mail_settings_are_encrypted_confirmed_and_rechecked_after_sync() {
    use super::mail::configuration::{MailConfigurationKey, load_mailer};
    let directory = Directory::new();
    let original = initialized(&directory);
    let settings = Directory::new();
    let path = settings.0.join("smtp.enc");
    let roots = super::mail::smtp::tests::pki().0;
    let payload = || {
        Zeroizing::new(br#"{"smtp":{"version":1,"host":"smtp.example.test","address":"8.8.8.8","port":465},"mailbox":"sender@example.test","authorization":"synthetic-app-password"}"#.to_vec())
    };
    let mail_key = || MailConfigurationKey::new(Zeroizing::new([21; 32])).unwrap();
    let login = || {
        plan(original["recordHash"].as_str())
            .login(
                &directory.path(),
                key(),
                original["password"].as_str().unwrap(),
                std::time::Instant::now(),
                &|| Ok(()),
            )
            .unwrap()
    };
    let mut session = login();
    let candidate = session
        .prepare_mail_configuration(&path, None, mail_key(), payload(), &roots, &|| Ok(()))
        .unwrap();
    assert_eq!(
        candidate.commit(&"0".repeat(64)).err(),
        Some("mail_configuration_confirmation")
    );
    assert!(!path.exists());
    let candidate = session
        .prepare_mail_configuration(&path, None, mail_key(), payload(), &roots, &|| Ok(()))
        .unwrap();
    let hash = candidate.record_hash().to_owned();
    assert_eq!(candidate.commit(&hash).unwrap(), hash);
    let bytes = fs::read(&path).unwrap();
    assert_eq!(bytes.len(), super::mail::configuration::CIPHERTEXT_CHARS);
    for forbidden in [
        b"smtp.example.test".as_slice(),
        b"sender@example.test",
        b"synthetic-app-password",
    ] {
        assert!(!bytes.windows(forbidden.len()).any(|b| b == forbidden));
    }
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert!(
        load_mailer(
            &path,
            &"b".repeat(64),
            &hash,
            mail_key(),
            &roots,
            &|| Ok(())
        )
        .is_err()
    );
    assert!(
        load_mailer(
            &path,
            &"a".repeat(64),
            &"0".repeat(64),
            mail_key(),
            &roots,
            &|| Ok(())
        )
        .is_err()
    );
    assert!(
        load_mailer(
            &path,
            &"a".repeat(64),
            &hash,
            MailConfigurationKey::new(Zeroizing::new([22; 32])).unwrap(),
            &roots,
            &|| Ok(())
        )
        .is_err()
    );
    let mailer = load_mailer(
        &path,
        &"a".repeat(64),
        &hash,
        mail_key(),
        &roots,
        &|| Ok(()),
    )
    .unwrap();
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let send = || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        mailer.send(
            mail::VerificationMail::new(
                Zeroizing::new("recipient@example.test".into()),
                Zeroizing::new("12345678".into()),
                deadline,
            )
            .unwrap(),
            &mail::MailControl::new(deadline, &cancelled),
        )
    };
    let mut corrupted = bytes.clone();
    corrupted[100] ^= 1;
    fs::write(&path, &corrupted).unwrap();
    assert_eq!(send(), Err(mail::MailError::NotSent));
    fs::write(&path, &bytes).unwrap();
    assert_eq!(send(), Err(mail::MailError::Unavailable));
    let check = || {
        if fs::read_dir(&settings.0).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .as_encoded_bytes()
                .ends_with(b".pending")
        }) {
            Err("account_cancelled")
        } else {
            Ok(())
        }
    };
    let mut session = login();
    let candidate = session
        .prepare_mail_configuration(&path, Some(&hash), mail_key(), payload(), &roots, &check)
        .unwrap();
    let proposed = candidate.record_hash().to_owned();
    assert_eq!(candidate.commit(&proposed).err(), Some("account_cancelled"));
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(fs::read_dir(&settings.0).unwrap().count(), 2);
    assert_eq!(
        session.whoami(std::io::sink(), &|| Ok(())).err(),
        Some("account_session_closed")
    );
    let admin_bytes = fs::read(directory.path()).unwrap();
    let changed = std::cell::Cell::new(false);
    let revoke = || {
        if !changed.get()
            && fs::read_dir(&settings.0).unwrap().any(|e| {
                e.unwrap()
                    .file_name()
                    .as_encoded_bytes()
                    .ends_with(b".pending")
            })
        {
            let mut bytes = admin_bytes.clone();
            bytes[0] ^= 1;
            fs::write(directory.path(), bytes).unwrap();
            changed.set(true);
        }
        Ok(())
    };
    let mut session = login();
    let candidate = session
        .prepare_mail_configuration(&path, Some(&hash), mail_key(), payload(), &roots, &revoke)
        .unwrap();
    let proposed = candidate.record_hash().to_owned();
    assert_eq!(
        candidate.commit(&proposed).err(),
        Some("account_session_revoked")
    );
    assert!(changed.get());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::write(directory.path(), admin_bytes).unwrap();
    let mut session = login();
    let candidate =
        session
            .prepare_mail_configuration(&path, Some(&hash), mail_key(), payload(), &roots, &|| {
                Ok(())
            })
            .unwrap();
    let next = candidate.record_hash().to_owned();
    assert_eq!(candidate.revision(), 2);
    candidate.commit(&next).unwrap();
    assert!(
        load_mailer(
            &path,
            &"a".repeat(64),
            &hash,
            mail_key(),
            &roots,
            &|| Ok(())
        )
        .is_err()
    );
    assert!(
        load_mailer(
            &path,
            &"a".repeat(64),
            &next,
            mail_key(),
            &roots,
            &|| Ok(())
        )
        .is_ok()
    );
}

#[test]
fn administrator_mail_test_rechecks_authority_and_preserves_unknown_without_replay() {
    use super::mail::{
        MailControl, MailError, MailMessage, MailTransport, SubmissionError, VerificationMailer,
    };
    use super::verification::EmailChallenges;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize},
    };
    use std::time::{Duration, Instant};
    struct Sender {
        path: PathBuf,
        revoke: bool,
        calls: Arc<AtomicUsize>,
    }
    impl MailTransport for Sender {
        fn challenge_limits(
            &self,
        ) -> Result<crate::accounts::mail::configuration::MailLimits, &'static str> {
            Ok(crate::accounts::mail::configuration::MailLimits::default())
        }
        // This synthetic adapter opts into challenge tests only. Production uses
        // the selected configuration's encrypted ledger, tested separately.
        fn verification_mailbox(
            &self,
            _: &[u8; 32],
            _: &str,
            control: &MailControl<'_>,
        ) -> Result<Zeroizing<[u8; 32]>, &'static str> {
            control.check().map_err(|_| "synthetic_control")?;
            Ok(Zeroizing::new([1; 32]))
        }
        fn reserve_verification(
            &self,
            _: &[u8; 32],
            control: &MailControl<'_>,
        ) -> Result<(), &'static str> {
            control.check().map_err(|_| "synthetic_control")
        }

        fn submit(&self, _: MailMessage<'_>, _: &MailControl<'_>) -> Result<(), SubmissionError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.revoke {
                fs::write(&self.path, "0".repeat(CIPHERTEXT_CHARS)).unwrap();
            }
            Ok(())
        }
    }
    let directory = Directory::new();
    let original = initialized(&directory);
    let bytes = fs::read(directory.path()).unwrap();
    let login = || {
        plan(original["recordHash"].as_str())
            .login(
                &directory.path(),
                key(),
                original["password"].as_str().unwrap(),
                Instant::now(),
                &|| Ok(()),
            )
            .unwrap()
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(10), &cancelled);
    let mut session = login();
    let sender = VerificationMailer::with_transport(Sender {
        path: directory.path(),
        revoke: true,
        calls: calls.clone(),
    });
    let mut challenges = EmailChallenges::new(&"a".repeat(64)).unwrap();
    let issued = session
        .issue_mail_test(
            &mut challenges,
            Zeroizing::new("user@example.test".into()),
            &sender,
            &control,
        )
        .unwrap();
    assert_eq!(issued.submission, Err(MailError::DeliveryUnknown));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    fs::write(directory.path(), &bytes).unwrap();
    assert_eq!(
        session
            .issue_mail_test(
                &mut challenges,
                Zeroizing::new("other@example.test".into()),
                &sender,
                &control
            )
            .err(),
        Some("account_session_closed")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    session.logout();
    let mut session = login();
    let mut wrong = EmailChallenges::new(&"b".repeat(64)).unwrap();
    assert_eq!(
        session
            .issue_mail_test(
                &mut wrong,
                Zeroizing::new("user@example.test".into()),
                &sender,
                &control
            )
            .err(),
        Some("account_deployment_mismatch")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    session.logout();
    let mut session = login();
    let sender = VerificationMailer::with_transport(Sender {
        path: directory.path(),
        revoke: false,
        calls: calls.clone(),
    });
    let mut fresh = EmailChallenges::new(&"a".repeat(64)).unwrap();
    assert!(
        session
            .issue_mail_test(
                &mut fresh,
                Zeroizing::new("user@example.test".into()),
                &sender,
                &control
            )
            .unwrap()
            .submission
            .is_ok()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    session.logout();
}
