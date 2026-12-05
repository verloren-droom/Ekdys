use super::devices::{enroll, public, signer};
use super::*;

#[derive(Default)]
struct Delivery {
    code: Zeroizing<String>,
    recipient: Zeroizing<String>,
    unknown: bool,
    revoke: Option<PathBuf>,
}
struct Capture(Arc<Mutex<Delivery>>);
impl MailTransport for Capture {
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

    fn submit(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), SubmissionError> {
        control.check().unwrap();
        let prefix = match message.subject() {
            "Ekdys 更换邮箱验证码" => "更换邮箱验证码：",
            "Ekdys 普通账号恢复验证码" => "普通账号恢复验证码：",
            _ => panic!("unexpected verification purpose"),
        };
        let mut delivery = self.0.lock().unwrap();
        delivery.code = secret(
            message
                .text()
                .strip_prefix(prefix)
                .unwrap()
                .split_once('\n')
                .unwrap()
                .0,
        );
        delivery.recipient = secret(message.recipient());
        assert!(message.text().contains("撤销旧密码及全部设备"));
        if let Some(path) = &delivery.revoke {
            fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        if delivery.unknown {
            Err(SubmissionError::Unknown)
        } else {
            Ok(())
        }
    }
}
struct ChangeMail {
    challenges: EmailChallenges,
    mailer: VerificationMailer,
    delivery: Arc<Mutex<Delivery>>,
}
impl ChangeMail {
    fn new() -> Self {
        let delivery = Arc::new(Mutex::new(Delivery::default()));
        Self {
            challenges: EmailChallenges::new(DEPLOYMENT).unwrap(),
            mailer: VerificationMailer::with_transport(Capture(delivery.clone())),
            delivery,
        }
    }
    fn code(&self) -> Zeroizing<String> {
        self.delivery.lock().unwrap().code.clone()
    }
}
fn login(
    owner: &mut UserDirectory,
    id: &str,
    password: &str,
    control: &MailControl<'_>,
) -> UserSession {
    owner.login(id, password, Instant::now(), control).unwrap()
}

#[test]
fn email_change_preserves_identity_revokes_credentials_devices_and_reopens_with_new_mailbox() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut registration = Mail::new();
    let (id, password) = activate(&mut owner, &mut registration, "old@example.test", &control);
    let (bob, bob_password) = activate(&mut owner, &mut registration, "bob@example.test", &control);
    let mut session = login(&mut owner, &id, &password, &control);
    let mut old = login(&mut owner, &id, &password, &control);
    let mut other = login(&mut owner, &bob, &bob_password, &control);
    let signer = signer(89);
    let generation = enroll(&mut owner, &mut session, &signer, &control);
    let challenge = owner
        .prepare_device_login(&id, generation, &public(&signer), Instant::now(), &control)
        .unwrap();
    let signature = signer.sign(challenge.message());
    let mut device = challenge
        .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
        .unwrap();
    let pending = owner
        .prepare_device_login(&id, generation, &public(&signer), Instant::now(), &control)
        .unwrap();
    let pending_signature = signer.sign(pending.message());
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let mut recovery = ChangeMail::new();
    let old_recovery = administrator
        .issue_user_recovery(
            &mut owner,
            &mut recovery.challenges,
            &id,
            &recovery.mailer,
            &control,
        )
        .unwrap();
    let old_binding = [1; 32];
    let old_salt = owner.active().unwrap().users[0].material[..32].to_vec();
    let mut mail = ChangeMail::new();
    mail.delivery.lock().unwrap().unknown = true;
    let mut change = owner
        .prepare_email_change(
            &mut session,
            &password,
            secret("New@EXAMPLE.test"),
            &control,
        )
        .unwrap();
    let issued = change
        .issue(&mut mail.challenges, &mail.mailer, &control)
        .unwrap();
    assert_eq!(
        issued.submission,
        Err(crate::accounts::mail::MailError::DeliveryUnknown)
    );
    assert_eq!(
        mail.delivery.lock().unwrap().recipient.as_str(),
        "New@example.test"
    );
    assert!(
        mail.challenges
            .verify(issued.id, secret("New@example.test"), mail.code(), &control)
            .is_err()
    );
    assert!(
        mail.challenges
            .verify_recovery(
                issued.id,
                secret("New@example.test"),
                mail.code(),
                old_binding,
                &control
            )
            .is_err()
    );
    let prepared = change
        .verify(
            &mut mail.challenges,
            (issued.id, mail.delivery.lock().unwrap().code.clone()),
            &control,
        )
        .unwrap();
    let hash = prepared.candidate().record_hash().to_owned();
    let mut output = Zeroizing::new(Vec::new());
    prepared.commit(&hash, &mut *output).unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(receipt["id"], id);
    assert_eq!(receipt["role"], "user");
    let replacement = secret(receipt["password"].as_str().unwrap());
    assert_ne!(replacement, password);
    assert_eq!(
        whoami(&mut owner, &mut old, &control).err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        whoami(&mut owner, &mut device, &control).err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        pending
            .authenticate(&mut owner, &pending_signature.as_ref().try_into().unwrap())
            .err(),
        Some("account_session_revoked")
    );
    assert_eq!(whoami(&mut owner, &mut other, &control).unwrap(), bob);
    assert_eq!(
        owner.active().unwrap().users[0].device_generation,
        generation
    );
    assert!(owner.active().unwrap().users[0].devices.is_empty());
    assert_eq!(
        owner.active().unwrap().users[0].email.as_str(),
        "New@example.test"
    );
    assert_ne!(owner.active().unwrap().users[0].material[..32], old_salt);
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("account_unauthorized")
    );
    assert!(
        mail.challenges
            .verify_email_change(
                issued.id,
                secret("New@example.test"),
                mail.code(),
                [0; 32],
                &control
            )
            .is_err()
    );
    let ciphertext = fs::read_to_string(directory.path()).unwrap();
    for value in [
        "old@example.test",
        "New@example.test",
        password.as_str(),
        replacement.as_str(),
        mail.code().as_str(),
    ] {
        assert!(!ciphertext.contains(value));
    }
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    login(&mut owner, &id, &replacement, &control).logout();
    assert_eq!(
        owner.active().unwrap().users[0].email.as_str(),
        "New@example.test"
    );
    assert_eq!(
        administrator
            .prepare_user_recovery(
                &mut owner,
                &mut recovery.challenges,
                &id,
                (
                    old_recovery.id,
                    recovery.delivery.lock().unwrap().code.clone()
                ),
                &control
            )
            .err(),
        Some("user_recovery_rejected")
    );
    assert_eq!(owner.selection().err(), Some("user_directory_retired"));
    owner.close().unwrap();
}

#[test]
fn email_change_rejects_wrong_password_unchanged_conflicting_invalid_and_disabled_mailboxes() {
    for mode in ["password", "same", "conflict", "disabled", "invalid"] {
        let directory = Directory::new();
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let mut registration = Mail::new();
        let (id, password) = activate(
            &mut owner,
            &mut registration,
            "alice@example.test",
            &control,
        );
        let (bob, _) = activate(&mut owner, &mut registration, "bob@example.test", &control);
        if mode == "disabled" {
            let admin = Admin::new(DEPLOYMENT);
            let mut administrator = admin.login();
            let prepared = administrator
                .prepare_user_disablement(&mut owner, &bob, &control)
                .unwrap();
            let hash = prepared.candidate().record_hash().to_owned();
            prepared.commit(&hash).unwrap();
        }
        let original = fs::read(directory.path()).unwrap();
        let mut session = login(&mut owner, &id, &password, &control);
        let mailbox = match mode {
            "same" => "alice@EXAMPLE.test",
            "conflict" | "disabled" => "bob@example.test",
            "invalid" => "bad\n@example.test",
            _ => "new@example.test",
        };
        assert_eq!(
            owner
                .prepare_email_change(
                    &mut session,
                    if mode == "password" {
                        "wrong"
                    } else {
                        &password
                    },
                    secret(mailbox),
                    &control
                )
                .err(),
            Some(if mode == "password" {
                "account_unauthorized"
            } else {
                "user_email_change_rejected"
            })
        );
        assert_eq!(
            whoami(&mut owner, &mut session, &control).err(),
            Some("account_session_closed")
        );
        assert_eq!(fs::read(directory.path()).unwrap(), original);
        login(&mut owner, &id, &password, &control).logout();
        owner.close().unwrap();
    }
}

#[test]
fn email_change_requires_password_session_and_spends_the_original_durable_budget() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(&mut owner, &mut Mail::new(), "alice@example.test", &control);
    let mut session = login(&mut owner, &id, &password, &control);
    let signer = signer(90);
    let generation = enroll(&mut owner, &mut session, &signer, &control);
    let challenge = owner
        .prepare_device_login(&id, generation, &public(&signer), Instant::now(), &control)
        .unwrap();
    let signature = signer.sign(challenge.message());
    let mut device = challenge
        .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
        .unwrap();
    assert_eq!(
        owner
            .prepare_email_change(&mut device, &password, secret("new@example.test"), &control)
            .err(),
        Some("user_device_password_required")
    );
    for _ in 0..6 {
        drop(
            owner
                .prepare_email_change(
                    &mut session,
                    &password,
                    secret("new@example.test"),
                    &control,
                )
                .unwrap(),
        );
    }
    let hash = owner.selection().unwrap().record_hash().to_owned();
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("user_login_rate_limited")
    );
    owner.close().unwrap();
}

#[test]
fn email_change_rejects_foreign_purpose_binding_deployment_and_five_wrong_guesses() {
    for mode in [
        "registration",
        "recovery",
        "binding",
        "deployment",
        "guesses",
    ] {
        let directory = Directory::new();
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let (id, password) = activate(&mut owner, &mut Mail::new(), "alice@example.test", &control);
        let mut session = login(&mut owner, &id, &password, &control);
        let original = fs::read(directory.path()).unwrap();
        let mut mail = ChangeMail::new();
        let mut change = owner
            .prepare_email_change(
                &mut session,
                &password,
                secret("new@example.test"),
                &control,
            )
            .unwrap();
        if mode == "deployment" {
            mail.challenges = EmailChallenges::new(OTHER).unwrap();
        }
        if mode == "deployment" {
            assert_eq!(
                change
                    .issue(&mut mail.challenges, &mail.mailer, &control)
                    .err(),
                Some("account_deployment_mismatch")
            );
            drop(change);
        } else {
            let issued = change
                .issue(&mut mail.challenges, &mail.mailer, &control)
                .unwrap();
            let code = mail.code();
            if mode == "guesses" {
                for _ in 0..5 {
                    assert!(
                        mail.challenges
                            .verify(
                                issued.id,
                                secret("new@example.test"),
                                secret("invalid"),
                                &control
                            )
                            .is_err()
                    );
                }
            }
            if mode == "binding" {
                assert!(
                    mail.challenges
                        .verify_email_change(
                            issued.id,
                            secret("new@example.test"),
                            code.clone(),
                            [0; 32],
                            &control
                        )
                        .is_err()
                );
                // A wrong binding spends a guess but cannot consume a valid proof.
                drop(
                    change
                        .verify(&mut mail.challenges, (issued.id, code), &control)
                        .unwrap(),
                );
            } else if mode == "recovery" {
                let mut foreign = ChangeMail::new();
                let challenge = foreign
                    .challenges
                    .issue_recovery(
                        secret("new@example.test"),
                        [3; 32],
                        &foreign.mailer,
                        &control,
                    )
                    .unwrap();
                assert_eq!(
                    change
                        .verify(
                            &mut foreign.challenges,
                            (challenge.id, foreign.delivery.lock().unwrap().code.clone()),
                            &control
                        )
                        .err(),
                    Some("user_email_change_rejected")
                );
            } else if mode == "registration" {
                // The reverse direction must reject a valid foreign-purpose code.
                let mut foreign = Mail::new();
                let challenge = foreign
                    .owner
                    .issue(secret("new@example.test"), &foreign.mailer, &control)
                    .unwrap();
                let result = change.verify(
                    &mut foreign.owner,
                    (challenge.id, foreign.code.lock().unwrap().clone()),
                    &control,
                );
                assert_eq!(result.err(), Some("user_email_change_rejected"));
            } else {
                assert_eq!(
                    change
                        .verify(&mut mail.challenges, (issued.id, code), &control)
                        .err(),
                    Some("user_email_change_rejected")
                );
            }
        }
        assert_eq!(fs::read(directory.path()).unwrap(), original);
        owner.close().unwrap();
    }
}

#[test]
fn email_change_precommit_refusals_preserve_original_and_release_for_recovery() {
    for mode in ["confirmation", "cancel", "source", "session"] {
        let directory = Directory::new();
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let (id, password) = activate(&mut owner, &mut Mail::new(), "alice@example.test", &control);
        let mut session = login(&mut owner, &id, &password, &control);
        let original = fs::read(directory.path()).unwrap();
        let original_hash = owner.selection().unwrap().record_hash().to_owned();
        let mut mail = ChangeMail::new();
        let mut change = owner
            .prepare_email_change(
                &mut session,
                &password,
                secret("new@example.test"),
                &control,
            )
            .unwrap();
        let issued = change
            .issue(&mut mail.challenges, &mail.mailer, &control)
            .unwrap();
        if mode == "session" {
            drop(change);
            session.expires = Instant::now();
            assert_eq!(
                owner
                    .prepare_email_change(
                        &mut session,
                        &password,
                        secret("another@example.test"),
                        &control
                    )
                    .err(),
                Some("account_session_expired")
            );
        } else {
            let prepared = change
                .verify(
                    &mut mail.challenges,
                    (issued.id, mail.delivery.lock().unwrap().code.clone()),
                    &control,
                )
                .unwrap();
            let hash = prepared.candidate().record_hash().to_owned();
            let mut expected = original.clone();
            let error = match mode {
                "confirmation" => "user_directory_confirmation",
                "cancel" => {
                    cancel.store(true, Ordering::Relaxed);
                    "user_directory_cancelled_or_expired"
                }
                "source" => {
                    expected[100] ^= 1;
                    fs::write(directory.path(), &expected).unwrap();
                    "account_source_changed"
                }
                _ => unreachable!(),
            };
            let mut output = Vec::new();
            let wrong = "0".repeat(64);
            assert_eq!(
                prepared
                    .commit(
                        if mode == "confirmation" {
                            &wrong
                        } else {
                            &hash
                        },
                        &mut output
                    )
                    .err(),
                Some(error)
            );
            assert!(output.is_empty());
            assert_eq!(fs::read(directory.path()).unwrap(), expected);
            assert_eq!(owner.selection().err(), Some("user_directory_retired"));
        }
        cancel.store(false, Ordering::Relaxed);
        owner.close().unwrap();
        if mode == "source" {
            fs::write(directory.path(), &original).unwrap();
        }
        let mut reopened = directory.open(&original_hash, &control);
        login(&mut reopened, &id, &password, &control).logout();
        reopened.close().unwrap();
    }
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
fn email_change_lost_delivery_is_unknown_keeps_new_record_and_requires_new_login() {
    for cancel_after_write in [false, true] {
        let directory = Directory::new();
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let (id, password) = activate(&mut owner, &mut Mail::new(), "alice@example.test", &control);
        let mut session = login(&mut owner, &id, &password, &control);
        let mut mail = ChangeMail::new();
        let mut change = owner
            .prepare_email_change(
                &mut session,
                &password,
                secret("new@example.test"),
                &control,
            )
            .unwrap();
        let issued = change
            .issue(&mut mail.challenges, &mail.mailer, &control)
            .unwrap();
        let prepared = change
            .verify(
                &mut mail.challenges,
                (issued.id, mail.delivery.lock().unwrap().code.clone()),
                &control,
            )
            .unwrap();
        let hash = prepared.candidate().record_hash().to_owned();
        let mut output = LostDelivery {
            bytes: Zeroizing::new(Vec::new()),
            cancel: &cancel,
            cancel_after_write,
        };
        assert_eq!(
            prepared.commit(&hash, &mut output).err(),
            Some("user_email_change_unknown")
        );
        assert_eq!(owner.selection().err(), Some("user_directory_retired"));
        assert_eq!(
            record_hash(&fs::read_to_string(directory.path()).unwrap()),
            hash
        );
        assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
        cancel.store(false, Ordering::Relaxed);
        let receipt: serde_json::Value = serde_json::from_slice(&output.bytes).unwrap();
        let mut owner = directory.open(&hash, &control);
        assert_eq!(
            owner.active().unwrap().users[0].email.as_str(),
            "new@example.test"
        );
        assert_eq!(
            owner.login(&id, &password, Instant::now(), &control).err(),
            Some("account_unauthorized")
        );
        login(
            &mut owner,
            &id,
            receipt["password"].as_str().unwrap(),
            &control,
        )
        .logout();
        owner.close().unwrap();
    }
}

#[test]
fn email_change_source_revocation_after_submission_returns_same_challenge_unknown_and_retires() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(&mut owner, &mut Mail::new(), "alice@example.test", &control);
    let mut session = login(&mut owner, &id, &password, &control);
    let original = fs::read(directory.path()).unwrap();
    let hash = owner.selection().unwrap().record_hash().to_owned();
    let mut mail = ChangeMail::new();
    mail.delivery.lock().unwrap().revoke = Some(directory.path());
    let mut change = owner
        .prepare_email_change(
            &mut session,
            &password,
            secret("new@example.test"),
            &control,
        )
        .unwrap();
    let issued = change
        .issue(&mut mail.challenges, &mail.mailer, &control)
        .unwrap();
    assert_eq!(
        issued.submission,
        Err(crate::accounts::mail::MailError::DeliveryUnknown)
    );
    assert_eq!(
        change
            .verify(
                &mut mail.challenges,
                (issued.id, mail.delivery.lock().unwrap().code.clone()),
                &control
            )
            .err(),
        Some("user_directory_retired")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(owner.selection().err(), Some("user_directory_retired"));
    let mut fresh = directory.open(&hash, &control);
    login(&mut fresh, &id, &password, &control).logout();
    fresh.close().unwrap();
}
