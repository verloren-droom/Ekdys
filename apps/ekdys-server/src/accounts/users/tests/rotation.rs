use super::devices::{enroll, public, signer};
use super::*;

fn login(
    owner: &mut UserDirectory,
    id: &str,
    password: &str,
    control: &MailControl<'_>,
) -> UserSession {
    owner.login(id, password, Instant::now(), control).unwrap()
}

#[test]
fn in_flight_password_login_rejects_rotated_credentials_and_survives_unrelated_changes() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let (alice, password) = activate(&mut owner, &mut mail, "alice@example.test", &control);
    let (bob, other_password) = activate(&mut owner, &mut mail, "bob@example.test", &control);
    let mut session = login(&mut owner, &alice, &password, &control);
    let alice_attempt = owner
        .prepare_password_login(&alice, Instant::now(), &control)
        .unwrap();
    let bob_attempt = owner
        .prepare_password_login(&bob, Instant::now(), &control)
        .unwrap();
    let rotation = owner
        .prepare_password_rotation(&mut session, &password, &control)
        .unwrap();
    let hash = rotation.candidate().record_hash().to_owned();
    let mut receipt = Zeroizing::new(Vec::new());
    rotation.commit(&hash, &mut *receipt).unwrap();

    assert_eq!(
        owner
            .finish_password_login(alice_attempt.verify(&password), &control)
            .err(),
        Some("account_unauthorized")
    );
    let mut bob_session = owner
        .finish_password_login(bob_attempt.verify(&other_password), &control)
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut bob_session, &control).unwrap(), bob);
    owner.close().unwrap();
}

#[test]
fn password_rotation_revokes_old_sessions_devices_challenges_and_recovers_after_reopen() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let (alice, password) = activate(&mut owner, &mut mail, "rotation@example.test", &control);
    let (bob, other_password) =
        activate(&mut owner, &mut mail, "unaffected@example.test", &control);
    let mut session = login(&mut owner, &alice, &password, &control);
    let mut old_session = login(&mut owner, &alice, &password, &control);
    let mut other_session = login(&mut owner, &bob, &other_password, &control);
    let signer = signer(51);
    let generation = enroll(&mut owner, &mut session, &signer, &control);
    let challenge = owner
        .prepare_device_login(
            &alice,
            generation,
            &public(&signer),
            Instant::now(),
            &control,
        )
        .unwrap();
    let signature = signer.sign(challenge.message());
    let mut device_session = challenge
        .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
        .unwrap();
    let pending = owner
        .prepare_device_login(
            &alice,
            generation,
            &public(&signer),
            Instant::now(),
            &control,
        )
        .unwrap();
    let pending_signature = signer.sign(pending.message());
    let original = fs::read(directory.path()).unwrap();
    let prepared = owner
        .prepare_password_rotation(&mut session, &password, &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    let revision = prepared.candidate().revision();
    let mut encoded = Zeroizing::new(Vec::new());
    let selected = prepared.commit(&hash, &mut *encoded).unwrap();
    assert_eq!(selected.revision(), revision);
    assert_eq!(selected.record_hash(), hash);
    let receipt: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(receipt["id"], alice);
    assert_eq!(receipt["role"], "user");
    assert_eq!(receipt["recordHash"], hash);
    assert_eq!(receipt["revision"], revision);
    let replacement = Zeroizing::new(receipt["password"].as_str().unwrap().to_string());
    assert_ne!(*replacement, *password);
    let ciphertext = fs::read_to_string(directory.path()).unwrap();
    assert_eq!(ciphertext.len(), CIPHERTEXT_CHARS);
    assert_ne!(ciphertext.as_bytes(), original.as_slice());
    assert!(!ciphertext.contains(password.as_str()));
    assert!(!ciphertext.contains(replacement.as_str()));
    assert_eq!(
        owner.with_session(&mut session, &control, |_, current| current()),
        Err("account_session_closed")
    );
    assert_eq!(
        owner.with_session(&mut old_session, &control, |_, current| current()),
        Err("account_session_revoked")
    );
    assert_eq!(
        owner.with_session(&mut device_session, &control, |_, current| current()),
        Err("account_session_revoked")
    );
    assert_eq!(
        pending
            .authenticate(&mut owner, &pending_signature.as_ref().try_into().unwrap())
            .err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        owner
            .login(&alice, &password, Instant::now(), &control)
            .err(),
        Some("account_unauthorized")
    );
    owner
        .with_session(&mut other_session, &control, |identity, current| {
            assert_eq!(identity.id(), bob);
            current()
        })
        .unwrap();
    assert!(owner.active().unwrap().users[0].devices.is_empty());
    assert_eq!(
        owner.active().unwrap().users[0].device_generation,
        generation
    );
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    let mut fresh = login(&mut owner, &alice, &replacement, &control);
    assert_eq!(whoami(&mut owner, &mut fresh, &control).unwrap(), alice);
    fresh.logout();
    owner.close().unwrap();
}

#[test]
fn dropped_rotation_and_old_device_rejection_reenroll_and_reopen_share_durable_budget() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "rotation-reenroll@example.test",
        &control,
    );
    let mut session = login(&mut owner, &alice, &password, &control);
    let signer = signer(51);
    let generation = enroll(&mut owner, &mut session, &signer, &control);
    let challenge = owner
        .prepare_device_login(
            &alice,
            generation,
            &public(&signer),
            Instant::now(),
            &control,
        )
        .unwrap();
    let signature = signer.sign(challenge.message());
    challenge
        .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
        .unwrap()
        .logout();
    let original = fs::read(directory.path()).unwrap();
    // No publication or credential delivery merely by preparing and dropping.
    drop(
        owner
            .prepare_password_rotation(&mut session, &password, &control)
            .unwrap(),
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    owner
        .with_session(&mut session, &control, |_, current| current())
        .unwrap();
    let prepared = owner
        .prepare_password_rotation(&mut session, &password, &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    let mut encoded = Zeroizing::new(Vec::new());
    prepared.commit(&hash, &mut *encoded).unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    let replacement = Zeroizing::new(receipt["password"].as_str().unwrap().to_string());
    assert_eq!(
        owner
            .login(&alice, &password, Instant::now(), &control)
            .err(),
        Some("account_unauthorized")
    );
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    let mut fresh = login(&mut owner, &alice, &replacement, &control);
    assert_eq!(
        owner
            .prepare_device_login(
                &alice,
                generation,
                &public(&signer),
                Instant::now(),
                &control
            )
            .err(),
        Some("account_unauthorized")
    );
    let next = enroll(&mut owner, &mut fresh, &signer, &control);
    assert!(next > generation);
    let challenge = owner
        .prepare_device_login(&alice, next, &public(&signer), Instant::now(), &control)
        .unwrap();
    let signature = signer.sign(challenge.message());
    challenge
        .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
        .unwrap()
        .logout();
    fresh.logout();
    owner.close().unwrap();
}

#[test]
fn password_rotation_rejects_wrong_password_device_authority_and_shared_attempt_exhaustion() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "rotation-gates@example.test",
        &control,
    );
    let original = fs::read(directory.path()).unwrap();
    let mut session = login(&mut owner, &id, &password, &control);
    assert_eq!(
        owner
            .prepare_password_rotation(&mut session, &"0".repeat(64), &control)
            .err(),
        Some("account_unauthorized")
    );
    assert_eq!(
        owner.with_session(&mut session, &control, |_, current| current()),
        Err("account_session_closed")
    );
    let mut session = login(&mut owner, &id, &password, &control);
    let signer = signer(52);
    let generation = enroll(&mut owner, &mut session, &signer, &control);
    let current = fs::read(directory.path()).unwrap();
    assert_ne!(original, current);
    let challenge = owner
        .prepare_device_login(&id, generation, &public(&signer), Instant::now(), &control)
        .unwrap();
    let signature = signer.sign(challenge.message());
    let mut device = challenge
        .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
        .unwrap();
    assert_eq!(
        owner
            .prepare_password_rotation(&mut device, &password, &control)
            .err(),
        Some("user_device_password_required")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), current);
    // Rotation reauthentication consumes the same eight-attempt rolling budget.
    for _ in 0..4 {
        drop(
            owner
                .prepare_password_rotation(&mut session, &password, &control)
                .unwrap(),
        );
    }
    assert_eq!(
        owner
            .prepare_password_rotation(&mut session, &password, &control)
            .err(),
        Some("user_login_rate_limited")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), current);
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("user_login_rate_limited")
    );
    owner.close().unwrap();
}

#[test]
fn password_rotation_precommit_failures_write_nothing_and_release_the_owner() {
    for mode in ["confirmation", "cancel", "source"] {
        let directory = Directory::new();
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let (id, password) = activate(
            &mut owner,
            &mut Mail::new(),
            "rotation-fault@example.test",
            &control,
        );
        let original = fs::read(directory.path()).unwrap();
        let original_hash = owner.selection().unwrap().record_hash().to_string();
        let mut session = login(&mut owner, &id, &password, &control);
        let prepared = owner
            .prepare_password_rotation(&mut session, &password, &control)
            .unwrap();
        let hash = prepared.candidate().record_hash().to_string();
        let mut expected_file = original.clone();
        let expected = match mode {
            "confirmation" => "user_directory_confirmation",
            "cancel" => {
                cancel.store(true, Ordering::Relaxed);
                "user_directory_cancelled_or_expired"
            }
            "source" => {
                expected_file[100] ^= 1;
                fs::write(directory.path(), &expected_file).unwrap();
                "account_source_changed"
            }
            _ => unreachable!(),
        };
        let mut output = Vec::new();
        let wrong_hash = "0".repeat(64);
        assert_eq!(
            prepared
                .commit(
                    if mode == "confirmation" {
                        &wrong_hash
                    } else {
                        &hash
                    },
                    &mut output
                )
                .err(),
            Some(expected)
        );
        assert!(output.is_empty());
        assert_eq!(fs::read(directory.path()).unwrap(), expected_file);
        assert_eq!(owner.selection().err(), Some("user_directory_retired"));
        cancel.store(false, Ordering::Relaxed);
        if mode == "source" {
            fs::write(directory.path(), &original).unwrap();
        }
        let mut reopened = directory.open(&original_hash, &control);
        login(&mut reopened, &id, &password, &control).logout();
        reopened.close().unwrap();
    }
}

#[test]
fn password_rotation_expired_session_and_control_cannot_prepare_a_candidate() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "rotation-expiry@example.test",
        &control,
    );
    let original = fs::read(directory.path()).unwrap();
    let mut expired = login(&mut owner, &id, &password, &control);
    let mut valid = login(&mut owner, &id, &password, &control);
    expired.expires = Instant::now();
    assert_eq!(
        owner
            .prepare_password_rotation(&mut expired, &password, &control)
            .err(),
        Some("account_session_expired")
    );
    let elapsed = MailControl::new(Instant::now(), &cancel);
    assert_eq!(
        owner
            .prepare_password_rotation(&mut valid, &password, &elapsed)
            .err(),
        Some("user_directory_cancelled_or_expired")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    assert_eq!(owner.selection().err(), Some("user_directory_retired"));
}

struct LostDelivery<'a> {
    bytes: Zeroizing<Vec<u8>>,
    cancel: &'a AtomicBool,
    cancel_after_write: bool,
}
impl Write for LostDelivery<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        if self.cancel_after_write {
            self.cancel.store(true, Ordering::Relaxed);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if self.cancel_after_write {
            Ok(())
        } else {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
    }
}
#[test]
fn password_rotation_delivery_loss_is_unknown_preserves_candidate_and_requires_new_login() {
    for cancel_after_write in [false, true] {
        let directory = Directory::new();
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let (id, password) = activate(
            &mut owner,
            &mut Mail::new(),
            "rotation-delivery@example.test",
            &control,
        );
        let mut session = login(&mut owner, &id, &password, &control);
        let prepared = owner
            .prepare_password_rotation(&mut session, &password, &control)
            .unwrap();
        let hash = prepared.candidate().record_hash().to_string();
        let mut output = LostDelivery {
            bytes: Zeroizing::new(Vec::new()),
            cancel: &cancel,
            cancel_after_write,
        };
        assert_eq!(
            prepared.commit(&hash, &mut output).err(),
            Some("user_password_rotation_unknown")
        );
        assert_eq!(owner.selection().err(), Some("user_directory_retired"));
        assert_eq!(
            record_hash(&fs::read_to_string(directory.path()).unwrap()),
            hash
        );
        assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
        cancel.store(false, Ordering::Relaxed);
        let receipt: serde_json::Value = serde_json::from_slice(&output.bytes).unwrap();
        let mut reopened = directory.open(&hash, &control);
        assert_eq!(
            reopened
                .login(&id, &password, Instant::now(), &control)
                .err(),
            Some("account_unauthorized")
        );
        login(
            &mut reopened,
            &id,
            receipt["password"].as_str().unwrap(),
            &control,
        )
        .logout();
        reopened.close().unwrap();
    }
}
