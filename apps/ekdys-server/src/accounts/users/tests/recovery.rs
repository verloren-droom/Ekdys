use super::devices::{enroll, public, signer};
use super::*;
use crate::accounts::{AdministratorSession, verification::IssuedChallenge};
mod self_recovery;

#[derive(Default)]
struct Delivery {
    code: Zeroizing<String>,
    recipient: Zeroizing<String>,
    calls: usize,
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
        assert_eq!(message.subject(), "Ekdys 普通账号恢复验证码");
        let mut delivery = self.0.lock().unwrap();
        delivery.code = secret(
            message
                .text()
                .strip_prefix("普通账号恢复验证码：")
                .unwrap()
                .split_once('\n')
                .unwrap()
                .0,
        );
        delivery.recipient = secret(message.recipient());
        delivery.calls += 1;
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
struct RecoveryMail {
    challenges: EmailChallenges,
    mailer: VerificationMailer,
    delivery: Arc<Mutex<Delivery>>,
}
impl RecoveryMail {
    fn new() -> Self {
        let delivery = Arc::new(Mutex::new(Delivery::default()));
        Self {
            challenges: EmailChallenges::new(DEPLOYMENT).unwrap(),
            mailer: VerificationMailer::with_transport(Capture(delivery.clone())),
            delivery,
        }
    }
    fn issue(
        &mut self,
        administrator: &mut AdministratorSession,
        owner: &mut UserDirectory,
        id: &str,
        control: &MailControl<'_>,
    ) -> IssuedChallenge {
        administrator
            .issue_user_recovery(owner, &mut self.challenges, id, &self.mailer, control)
            .unwrap()
    }
    fn code(&self) -> Zeroizing<String> {
        self.delivery.lock().unwrap().code.clone()
    }
}

#[test]
fn recovery_revokes_password_devices_and_pending_login_preserves_others_then_reopens() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut registration = Mail::new();
    let (id, password) = activate(
        &mut owner,
        &mut registration,
        "Recovery@EXAMPLE.test",
        &control,
    );
    let (bob, other_password) = activate(
        &mut owner,
        &mut registration,
        "other@example.test",
        &control,
    );
    let mut old = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let mut other = owner
        .login(&bob, &other_password, Instant::now(), &control)
        .unwrap();
    let signer = signer(81);
    let generation = enroll(&mut owner, &mut old, &signer, &control);
    let pending = owner
        .prepare_device_login(&id, generation, &public(&signer), Instant::now(), &control)
        .unwrap();
    let signature = signer.sign(pending.message());
    let live = owner
        .prepare_device_login(&id, generation, &public(&signer), Instant::now(), &control)
        .unwrap();
    let signed = signer.sign(live.message());
    let mut device = live
        .authenticate(&mut owner, &signed.as_ref().try_into().unwrap())
        .unwrap();
    let mut administrator = admin.login();
    let mut mail = RecoveryMail::new();
    let issued = mail.issue(&mut administrator, &mut owner, &id, &control);
    assert_eq!(
        mail.delivery.lock().unwrap().recipient.as_str(),
        "Recovery@example.test"
    );
    // Recovery codes cannot be consumed as registration proofs.
    assert!(
        mail.challenges
            .verify(
                issued.id,
                secret("Recovery@example.test"),
                mail.code(),
                &control
            )
            .is_err()
    );
    let original = fs::read(directory.path()).unwrap();
    let prepared = administrator
        .prepare_user_recovery(
            &mut owner,
            &mut mail.challenges,
            &id,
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
    assert_eq!(receipt["recordHash"], hash);
    let replacement = secret(receipt["password"].as_str().unwrap());
    assert_ne!(*replacement, *password);
    assert_ne!(fs::read(directory.path()).unwrap(), original);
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
            .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
            .err(),
        Some("account_session_revoked")
    );
    assert_eq!(whoami(&mut owner, &mut other, &control).unwrap(), bob);
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("account_unauthorized")
    );
    assert!(owner.active().unwrap().users[0].devices.is_empty());
    assert_eq!(
        owner.active().unwrap().users[0].device_generation,
        generation
    );
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    let mut session = owner
        .login(&id, &replacement, Instant::now(), &control)
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut session, &control).unwrap(), id);
    assert!(enroll(&mut owner, &mut session, &signer, &control) > generation);
    session.logout();
    other.logout();
    administrator.logout();
    owner.close().unwrap();
    assert_eq!(mail.delivery.lock().unwrap().calls, 1);
}

#[test]
fn recovery_rejects_registration_wrong_account_directory_and_changed_credential() {
    for mode in ["registration", "account", "directory", "credential"] {
        let directory = Directory::new();
        let admin = Admin::new(DEPLOYMENT);
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let mut registration = Mail::new();
        let (id, password) = activate(
            &mut owner,
            &mut registration,
            "bound@example.test",
            &control,
        );
        let (bob, _) = activate(
            &mut owner,
            &mut registration,
            "bound-other@example.test",
            &control,
        );
        let mut administrator = admin.login();
        let mut mail = RecoveryMail::new();
        let (challenge, code) = if mode == "registration" {
            let issued = registration
                .owner
                .issue(secret("fresh@example.test"), &registration.mailer, &control)
                .unwrap();
            (issued.id, registration.code.lock().unwrap().clone())
        } else {
            (
                mail.issue(&mut administrator, &mut owner, &id, &control).id,
                mail.code(),
            )
        };
        let mut second = None;
        let target = if mode == "directory" {
            let directory = Directory::new();
            let mut another = directory.init(&control);
            activate(
                &mut another,
                &mut Mail::new(),
                "bound@example.test",
                &control,
            );
            second = Some((directory, another));
            &mut second.as_mut().unwrap().1
        } else {
            &mut owner
        };
        if mode == "credential" {
            let mut session = target
                .login(&id, &password, Instant::now(), &control)
                .unwrap();
            let prepared = target
                .prepare_password_rotation(&mut session, &password, &control)
                .unwrap();
            let hash = prepared.candidate().record_hash().to_owned();
            prepared.commit(&hash, std::io::sink()).unwrap();
        }
        let original = fs::read(target.active().unwrap().path.clone()).unwrap();
        let challenges = if mode == "registration" {
            &mut registration.owner
        } else {
            &mut mail.challenges
        };
        assert_eq!(
            administrator
                .prepare_user_recovery(
                    target,
                    challenges,
                    if mode == "account" { &bob } else { &id },
                    (challenge, code),
                    &control
                )
                .err(),
            Some("user_recovery_rejected")
        );
        assert!(target.0.is_none());
        assert_eq!(
            administrator.whoami(std::io::sink(), &|| Ok(())),
            Err("account_session_closed")
        );
        let path = if let Some((directory, _)) = &second {
            directory.path()
        } else {
            directory.path()
        };
        assert_eq!(fs::read(path).unwrap(), original);
    }
}

#[test]
fn recovery_drop_confirmation_cancel_and_revoked_administrator_never_publish() {
    for mode in [
        "drop",
        "confirmation",
        "cancel",
        "administrator",
        "directory",
    ] {
        let directory = Directory::new();
        let admin = Admin::new(DEPLOYMENT);
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let (id, password) = activate(
            &mut owner,
            &mut Mail::new(),
            "refused@example.test",
            &control,
        );
        let original = fs::read(directory.path()).unwrap();
        let original_hash = owner.selection().unwrap().record_hash().to_owned();
        let mut administrator = admin.login();
        let mut mail = RecoveryMail::new();
        let issued = mail.issue(&mut administrator, &mut owner, &id, &control);
        let code = mail.code();
        let prepared = administrator
            .prepare_user_recovery(
                &mut owner,
                &mut mail.challenges,
                &id,
                (issued.id, code.clone()),
                &control,
            )
            .unwrap();
        let hash = prepared.candidate().record_hash().to_owned();
        match mode {
            "drop" => drop(prepared),
            "confirmation" => {
                assert_eq!(
                    prepared.commit(OTHER, std::io::sink()).err(),
                    Some("user_directory_confirmation")
                );
            }
            "cancel" => {
                cancel.store(true, Ordering::Release);
                assert!(prepared.commit(&hash, std::io::sink()).is_err());
                cancel.store(false, Ordering::Release);
            }
            "administrator" => {
                fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o644))
                    .unwrap();
                assert!(prepared.commit(&hash, std::io::sink()).is_err());
                fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o600))
                    .unwrap();
            }
            "directory" => {
                fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
                assert!(prepared.commit(&hash, std::io::sink()).is_err());
                fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
            }
            _ => unreachable!(),
        }
        assert_eq!(fs::read(directory.path()).unwrap(), original);
        owner.close().unwrap();
        let mut owner = directory.open(&original_hash, &control);
        let mut fresh = owner
            .login(&id, &password, Instant::now(), &control)
            .unwrap();
        assert_eq!(whoami(&mut owner, &mut fresh, &control).unwrap(), id);
        fresh.logout();
        let mut administrator = admin.login();
        assert!(
            administrator
                .prepare_user_recovery(
                    &mut owner,
                    &mut mail.challenges,
                    &id,
                    (issued.id, code),
                    &control
                )
                .is_err()
        );
        owner.close().unwrap();
    }
}

#[test]
fn recovery_lost_or_revoked_delivery_preserves_candidate_and_reports_unknown() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    struct Revoke<'a> {
        path: PathBuf,
        output: &'a mut Vec<u8>,
    }
    impl Write for Revoke<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.output.extend_from_slice(bytes);
            fs::set_permissions(&self.path, fs::Permissions::from_mode(0o644))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    for mode in ["lost", "revoked"] {
        let directory = Directory::new();
        let admin = Admin::new(DEPLOYMENT);
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let (id, password) = activate(
            &mut owner,
            &mut Mail::new(),
            "unknown@example.test",
            &control,
        );
        let mut administrator = admin.login();
        let mut mail = RecoveryMail::new();
        mail.delivery.lock().unwrap().unknown = true;
        let issued = mail.issue(&mut administrator, &mut owner, &id, &control);
        assert_eq!(
            issued.submission,
            Err(crate::accounts::mail::MailError::DeliveryUnknown)
        );
        let code = mail.code();
        let prepared = administrator
            .prepare_user_recovery(
                &mut owner,
                &mut mail.challenges,
                &id,
                (issued.id, code),
                &control,
            )
            .unwrap();
        let hash = prepared.candidate().record_hash().to_owned();
        let mut output = Zeroizing::new(Vec::new());
        let result = if mode == "lost" {
            prepared.commit(&hash, Broken)
        } else {
            prepared.commit(
                &hash,
                Revoke {
                    path: admin.directory.path(),
                    output: &mut output,
                },
            )
        };
        assert_eq!(result.err(), Some("user_recovery_unknown"));
        assert!(owner.0.is_none());
        assert_eq!(
            record_hash(&fs::read_to_string(directory.path()).unwrap()),
            hash
        );
        fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
        let mut owner = directory.open(&hash, &control);
        assert_eq!(
            owner.login(&id, &password, Instant::now(), &control).err(),
            Some("account_unauthorized")
        );
        if mode == "revoked" {
            let receipt: serde_json::Value = serde_json::from_slice(&output).unwrap();
            owner
                .login(
                    &id,
                    receipt["password"].as_str().unwrap(),
                    Instant::now(),
                    &control,
                )
                .unwrap()
                .logout();
        }
        owner.close().unwrap();
        assert_eq!(mail.delivery.lock().unwrap().calls, 1);
    }
}

#[test]
fn recovery_send_rejects_disabled_wrong_deployment_and_unavailable_then_keeps_possible_submission_unknown()
 {
    for mode in [
        "disabled",
        "deployment",
        "unavailable",
        "revoked-after-send",
    ] {
        let directory = Directory::new();
        let admin = Admin::new(DEPLOYMENT);
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let (id, _) = activate(
            &mut owner,
            &mut Mail::new(),
            "send-gates@example.test",
            &control,
        );
        let mut administrator = admin.login();
        let mut mail = RecoveryMail::new();
        if mode == "disabled" {
            let prepared = administrator
                .prepare_user_disablement(&mut owner, &id, &control)
                .unwrap();
            let hash = prepared.candidate().record_hash().to_owned();
            prepared.commit(&hash).unwrap();
        }
        if mode == "deployment" {
            mail.challenges = EmailChallenges::new(OTHER).unwrap();
        }
        if mode == "unavailable" {
            mail.mailer = VerificationMailer::default();
        }
        if mode == "revoked-after-send" {
            mail.delivery.lock().unwrap().revoke = Some(admin.directory.path());
        }
        let original = fs::read(directory.path()).unwrap();
        let result = administrator.issue_user_recovery(
            &mut owner,
            &mut mail.challenges,
            &id,
            &mail.mailer,
            &control,
        );
        if mode == "revoked-after-send" {
            assert_eq!(
                result.unwrap().submission,
                Err(crate::accounts::mail::MailError::DeliveryUnknown)
            );
            assert_eq!(mail.delivery.lock().unwrap().calls, 1);
            fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
        } else {
            assert!(result.is_err());
            assert_eq!(mail.delivery.lock().unwrap().calls, 0);
        }
        assert!(owner.0.is_none());
        assert_eq!(fs::read(directory.path()).unwrap(), original);
        assert_eq!(
            administrator.whoami(std::io::sink(), &|| Ok(())),
            Err("account_session_closed")
        );
    }
}
