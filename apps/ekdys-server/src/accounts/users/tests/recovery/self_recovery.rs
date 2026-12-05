use super::*;
use std::io;

#[test]
fn mailbox_proof_recovers_only_its_ordinary_identity_and_revokes_old_credentials() {
    let directory = Directory::new();
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = directory.init(&control);
    let mut registration = Mail::new();
    let (id, password) = activate(&mut owner, &mut registration, "self@example.test", &control);
    let (other, other_password) = activate(
        &mut owner,
        &mut registration,
        "other@example.test",
        &control,
    );
    let mut old = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let signer = signer(92);
    let generation = enroll(&mut owner, &mut old, &signer, &control);
    let mut mail = RecoveryMail::new();
    let result = {
        let mut recovery = owner
            .prepare_self_recovery(secret("self@EXAMPLE.test"), &control)
            .unwrap();
        let issued = recovery
            .issue(&mut mail.challenges, &mail.mailer, &control)
            .unwrap();
        assert_eq!(issued.submission, Ok(()));
        assert_eq!(
            mail.delivery.lock().unwrap().recipient.as_str(),
            "self@example.test"
        );
        assert!(
            recovery
                .verify(
                    &mut mail.challenges,
                    (issued.id, secret("invalid")),
                    &control
                )
                .is_err()
        );
        let code = mail.code();
        let prepared = recovery
            .verify(&mut mail.challenges, (issued.id, code.clone()), &control)
            .unwrap();
        let hash = prepared.candidate().record_hash().to_owned();
        let mut output = Zeroizing::new(Vec::with_capacity(512));
        prepared.commit(&hash, &mut *output).unwrap();
        assert!(
            recovery
                .verify(&mut mail.challenges, (issued.id, code), &control)
                .is_err()
        );
        serde_json::from_slice::<serde_json::Value>(&output).unwrap()
    };
    assert_eq!(result["id"], id);
    assert_eq!(result["role"], "user");
    assert_ne!(result["password"].as_str().unwrap(), password.as_str());
    assert!(
        owner
            .with_session(&mut old, &control, |_, current| current())
            .is_err()
    );
    assert!(
        owner
            .select_device(&id, generation, &public(&signer), &control)
            .is_err()
    );
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("account_unauthorized")
    );
    owner
        .login(
            &id,
            result["password"].as_str().unwrap(),
            Instant::now(),
            &control,
        )
        .unwrap()
        .logout();
    owner
        .login(&other, &other_password, Instant::now(), &control)
        .unwrap()
        .logout();
    owner.close().unwrap();
}

#[test]
fn missing_and_disabled_mailboxes_have_same_send_path_but_cannot_activate() {
    for disabled in [false, true] {
        let directory = Directory::new();
        let cancelled = AtomicBool::new(false);
        let control = control(&cancelled);
        let mut owner = directory.init(&control);
        if disabled {
            let (id, _) = activate(
                &mut owner,
                &mut Mail::new(),
                "absent@example.test",
                &control,
            );
            let admin = Admin::new(DEPLOYMENT);
            let mut administrator = admin.login();
            let change = administrator
                .prepare_user_disablement(&mut owner, &id, &control)
                .unwrap();
            let hash = change.candidate().record_hash().to_owned();
            change.commit(&hash).unwrap();
            administrator.logout();
        }
        let original = fs::read(directory.path()).unwrap();
        let mut mail = RecoveryMail::new();
        let mut recovery = owner
            .prepare_self_recovery(secret("absent@example.test"), &control)
            .unwrap();
        let issued = recovery
            .issue(&mut mail.challenges, &mail.mailer, &control)
            .unwrap();
        assert_eq!(issued.submission, Ok(()));
        assert_eq!(mail.delivery.lock().unwrap().calls, 1);
        let code = mail.code();
        assert_eq!(
            recovery
                .verify(&mut mail.challenges, (issued.id, code), &control)
                .err()
                .unwrap(),
            "user_recovery_rejected"
        );
        drop(recovery);
        assert_eq!(fs::read(directory.path()).unwrap(), original);
        owner.close().unwrap();
    }
}

#[test]
fn self_recovery_respects_attempts_expiry_and_exact_confirmation_without_changing_directory() {
    for mode in ["attempts", "expired", "confirmation"] {
        let directory = Directory::new();
        let cancelled = AtomicBool::new(false);
        let control = control(&cancelled);
        let mut owner = directory.init(&control);
        activate(
            &mut owner,
            &mut Mail::new(),
            "bounded@example.test",
            &control,
        );
        let original = fs::read(directory.path()).unwrap();
        let mut mail = RecoveryMail::new();
        let mut recovery = owner
            .prepare_self_recovery(secret("bounded@example.test"), &control)
            .unwrap();
        let issued = recovery
            .issue(&mut mail.challenges, &mail.mailer, &control)
            .unwrap();
        let code = mail.code();
        if mode == "attempts" {
            for _ in 0..5 {
                assert!(
                    recovery
                        .verify(
                            &mut mail.challenges,
                            (issued.id, secret("invalid")),
                            &control
                        )
                        .is_err()
                );
            }
            assert!(
                recovery
                    .verify(&mut mail.challenges, (issued.id, code), &control)
                    .is_err()
            );
        } else if mode == "expired" {
            let expired = MailControl::new(Instant::now(), &cancelled);
            assert!(
                recovery
                    .verify(&mut mail.challenges, (issued.id, code), &expired)
                    .is_err()
            );
        } else {
            let prepared = recovery
                .verify(&mut mail.challenges, (issued.id, code), &control)
                .unwrap();
            let mut output = Vec::new();
            assert_eq!(
                prepared.commit(&"0".repeat(64), &mut output).err(),
                Some("user_directory_confirmation")
            );
            assert!(output.is_empty());
        }
        drop(recovery);
        assert_eq!(fs::read(directory.path()).unwrap(), original);
        owner.close().unwrap();
    }
}

#[test]
fn self_recovery_lost_credential_delivery_keeps_new_state_and_requires_explicit_reopen() {
    let directory = Directory::new();
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = directory.init(&control);
    let (id, password) = activate(&mut owner, &mut Mail::new(), "lost@example.test", &control);
    let mut mail = RecoveryMail::new();
    let candidate = {
        let mut recovery = owner
            .prepare_self_recovery(secret("lost@example.test"), &control)
            .unwrap();
        mail.delivery.lock().unwrap().unknown = true;
        let issued = recovery
            .issue(&mut mail.challenges, &mail.mailer, &control)
            .unwrap();
        assert_eq!(
            issued.submission,
            Err(crate::accounts::mail::MailError::DeliveryUnknown)
        );
        assert!(
            recovery
                .issue(&mut mail.challenges, &mail.mailer, &control)
                .is_err()
        );
        assert_eq!(mail.delivery.lock().unwrap().calls, 1);
        let code = mail.code();
        let prepared = recovery
            .verify(&mut mail.challenges, (issued.id, code), &control)
            .unwrap();
        let hash = prepared.candidate().record_hash().to_owned();
        struct Lost;
        impl Write for Lost {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        assert_eq!(
            prepared.commit(&hash, Lost).err(),
            Some("user_recovery_unknown")
        );
        hash
    };
    assert_eq!(owner.selection().err(), Some("user_directory_retired"));
    owner.close().unwrap();
    let mut reopened = directory.open(&candidate, &control);
    assert_eq!(
        reopened
            .login(&id, &password, Instant::now(), &control)
            .err(),
        Some("account_unauthorized")
    );
    reopened.close().unwrap();
}
