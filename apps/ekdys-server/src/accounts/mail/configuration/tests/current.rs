use super::*;
use crate::{
    current::Authority,
    test_support::{
        current::{serve_with, serve_with_fault},
        peer_pki::Pki,
    },
};

fn configured(f: &Fixture, hash: &str, probe: &Probe) -> ConfiguredMailer {
    let mut owner =
        ConfiguredMailer::open(&f.path, &"a".repeat(64), hash, key(), &f.roots, &|| Ok(()))
            .unwrap();
    owner
        .0
        .runtime
        .get_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .transport = Box::new(probe.clone());
    owner
}
fn authority(f: &Fixture, selected: Selection) -> Authority {
    let path = f.directory.join("current");
    fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    Authority::initialize(
        &path.join("record.enc"),
        selected,
        Zeroizing::new([0x64; 32]),
        &|| Ok(()),
    )
    .unwrap()
}

#[test]
fn independent_mail_current_covers_send_verification_rollback_and_fresh_recovery() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let probe = Probe::new(Ok(()));
    let pki = Pki::new();
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(60), &cancelled);
    assert_eq!(
        configured(&f, &hash, &probe).into_mailer().err(),
        Some("current_binding_required")
    );
    let mut owner = configured(&f, &hash, &probe);
    let selected = owner.current_selection(&control).unwrap();
    let mut authority = authority(&f, selected);
    let before = fs::read(f.budget()).unwrap();
    let latest = serve_with(&mut authority, &pki, |client| {
        owner.bind_current_authority(client, &control).unwrap();
        let mailer = owner.into_mailer().unwrap();
        let mut challenges = EmailChallenges::new(&"a".repeat(64)).unwrap();
        let issued = challenges
            .issue(
                Zeroizing::new("bound@example.test".into()),
                &mailer,
                &control,
            )
            .unwrap();
        let code = probe.code.lock().unwrap().clone();
        challenges
            .verify(
                issued.id,
                Zeroizing::new("bound@example.test".into()),
                code,
                &control,
            )
            .unwrap();
        let latest = fs::read(f.budget()).unwrap();
        fs::write(f.budget(), &before).unwrap();
        assert_eq!(
            send(&mailer, "rollback@example.test", &cancelled),
            Err(MailError::NotSent)
        );
        assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
        fs::write(f.budget(), &latest).unwrap();
        // Restoring valid bytes cannot revive the failed runtime.
        assert_eq!(
            send(&mailer, "restored@example.test", &cancelled),
            Err(MailError::Unavailable)
        );
        latest
    });
    assert_eq!(
        authority.state().unwrap().selection.revision,
        selected.revision + 2
    );
    assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
    assert_ne!(latest, before);
    fs::write(f.budget(), before).unwrap();
    serve_with(&mut authority, &pki, |client| {
        // A freshly opened copy cannot bind to the still-active original instance,
        // even with the same valid configuration and budget encryption keys.
        let mut stale = configured(&f, &hash, &probe);
        assert_eq!(
            stale.bind_current_authority(client, &control),
            Err("current_rejected")
        );
        assert_eq!(
            stale.current_selection(&control).err(),
            Some("mail_verification_budget_unavailable")
        );
    });
    assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
    fs::write(f.budget(), latest).unwrap();
    let mut reopened = configured(&f, &hash, &probe);
    let actual = reopened.current_selection(&control).unwrap();
    assert_eq!(actual.hash, authority.state().unwrap().selection.hash);
    authority
        .activate(authority.state().unwrap().generation, actual, &|| Ok(()))
        .unwrap();
    serve_with(&mut authority, &pki, |client| {
        reopened.bind_current_authority(client, &control).unwrap();
        assert_eq!(
            send(
                &reopened.into_mailer().unwrap(),
                "recovered@example.test",
                &cancelled
            ),
            Ok(())
        );
    });
    assert_eq!(probe.calls.load(Ordering::Relaxed), 2);
    authority.close().unwrap();
}

#[test]
fn lost_mail_reservation_receipt_keeps_usage_and_never_submits_or_retries() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let probe = Probe::new(Ok(()));
    let pki = Pki::new();
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(30), &cancelled);
    let mut owner = configured(&f, &hash, &probe);
    let selected = owner.current_selection(&control).unwrap();
    let mut authority = authority(&f, selected);
    let before = fs::read(f.budget()).unwrap();
    serve_with_fault(&mut authority, &pki, true, |client| {
        owner.bind_current_authority(client, &control).unwrap();
        let mailer = owner.into_mailer().unwrap();
        assert_eq!(
            send(&mailer, "lost@example.test", &cancelled),
            Err(MailError::NotSent)
        );
        assert_eq!(
            send(&mailer, "again@example.test", &cancelled),
            Err(MailError::Unavailable)
        );
    });
    assert_eq!(probe.calls.load(Ordering::Relaxed), 0);
    assert_ne!(fs::read(f.budget()).unwrap(), before);
    let state = authority.state().unwrap();
    assert!(state.pending.is_none());
    assert_eq!(state.selection.revision, selected.revision + 1);
    authority.close().unwrap();
}

#[test]
fn managed_mail_sender_is_revision_checked_encrypted_and_used_for_delivery() {
    use ekdys_peer::account::registration::{Change, MailSender};

    struct SenderProbe(Probe, SmtpPlan);
    impl MailTransport for SenderProbe {
        fn smtp_sender(&self) -> Option<(&str, &SmtpPlan, bool)> {
            Some(("sender@example.test", &self.1, false))
        }
        fn submit(&self, _: MailMessage<'_>, _: &MailControl<'_>) -> Result<(), SubmissionError> {
            Err(SubmissionError::NotSubmitted)
        }
        fn submit_as(
            &self,
            message: MailMessage<'_>,
            control: &MailControl<'_>,
            _: &SmtpCredentials,
        ) -> Result<(), SubmissionError> {
            self.0.submit(message, control)
        }
    }

    let f = Fixture::new();
    let hash = f.configure(None);
    let probe = Probe::new(Ok(()));
    let pki = Pki::new();
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(60), &cancelled);
    let path = f.path.with_file_name("approvals.enc");
    let deployment = "a".repeat(64);
    let approval_key = || Zeroizing::new([17; 32]);
    RegistrationApprovals::initialize(&path, &deployment, approval_key()).unwrap();
    let open = || RegistrationApprovals::open(&path, &deployment, approval_key()).unwrap();
    let approved = Arc::new(open());
    let current = || Ok(());
    assert_eq!(
        approved.change(Change::GetMailSender, &current).unwrap()["code"],
        "registration_mail_sender_unavailable",
    );
    assert_eq!(
        configured(&f, &hash, &probe)
            .into_managed_mailer(
                Arc::clone(&approved),
                &f.directory.join("roots.pem"),
                &control
            )
            .err(),
        Some("current_binding_required"),
    );
    assert_eq!(
        approved.change(Change::GetMailSender, &current).unwrap()["code"],
        "registration_mail_sender_unavailable",
    );
    let mut owner = configured(&f, &hash, &probe);
    owner
        .0
        .runtime
        .get_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .transport = Box::new(SenderProbe(
        probe.clone(),
        SmtpPlan::new(
            SmtpConfiguration::from_json(
                br#"{"version":1,"host":"smtp.invalid","address":"8.8.8.8","port":465}"#,
            )
            .unwrap(),
            &f.roots,
        )
        .unwrap(),
    ));
    let selected = owner.current_selection(&control).unwrap();
    let mut authority = authority(&f, selected);
    serve_with(&mut authority, &pki, |client| {
        owner.bind_current_authority(client, &control).unwrap();
        let mailer = owner
            .into_managed_mailer(approved, &f.directory.join("roots.pem"), &control)
            .unwrap();
        let administrator = open();
        let before = administrator
            .change(Change::GetMailSender, &current)
            .unwrap();
        assert_eq!(before["revision"], 1);
        assert_eq!(before["configured"], false);
        assert_eq!(before["mailbox"], "sender@example.test");
        let update = Change::SetMailSender {
            revision: 1,
            sender: MailSender {
                mailbox: "replacement@example.test".into(),
                authorization: Zeroizing::new("fixture-application-credential".into()),
            },
        };
        assert!(!format!("{update:?}").contains("fixture-application-credential"));
        assert!(
            administrator
                .change(update.clone(), &|| Err("revoked"))
                .is_err()
        );
        assert_eq!(
            administrator.change(update.clone(), &current).unwrap()["code"],
            "registration_mail_sender_unverified"
        );
        assert_eq!(
            open().change(Change::GetMailSender, &current).unwrap(),
            before
        );
        let saved = administrator
            .change_with_test_verification(update.clone(), &current)
            .unwrap();
        // A rejected replacement must preserve a previously working sender too.
        assert_eq!(
            administrator
                .change(
                    Change::SetMailSender {
                        revision: 2,
                        sender: MailSender {
                            mailbox: "invalid@example.test".into(),
                            authorization: Zeroizing::new("invalid".into())
                        },
                    },
                    &current
                )
                .unwrap()["code"],
            "registration_mail_sender_unverified"
        );
        assert_eq!(
            open().change(Change::GetMailSender, &current).unwrap(),
            saved
        );
        assert_eq!(saved["revision"], 2);
        assert_eq!(saved["mailbox"], "replacement@example.test");
        assert_eq!(saved["configured"], true);
        assert_eq!(saved.as_object().unwrap().len(), 5);
        assert!(!saved.to_string().contains("fixture-application-credential"));
        assert!(
            !fs::read_to_string(&path)
                .unwrap()
                .contains("fixture-application-credential")
        );
        assert_eq!(
            open().change(Change::GetMailSender, &current).unwrap(),
            saved
        );
        assert_eq!(
            administrator.change(update, &current).unwrap()["code"],
            "registration_mail_sender_changed",
        );
        assert_eq!(send(&mailer, "registered@example.test", &cancelled), Ok(()));
        assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
        drop(mailer);
        let lease = std::fs::File::open(&f.directory).unwrap();
        lease.try_lock().unwrap();
        let bind = |roots: &[u8]| {
            let plan = SmtpPlan::new(
                SmtpConfiguration::from_json(
                    br#"{"version":1,"host":"smtp.invalid","address":"8.8.8.8","port":465}"#,
                )
                .unwrap(),
                roots,
            )
            .unwrap();
            administrator
                .bind_mail_sender(
                    ekdys_core::encoding::parse_hex(&hash).unwrap(),
                    ("sender@example.test", &plan, false),
                    &f.directory.join("moved-roots.pem"),
                    &lease,
                    &current,
                )
                .unwrap();
            open().change(Change::GetMailSender, &current).unwrap()
        };
        assert_eq!(bind(&f.roots)["configured"], true);
        let replaced = bind(&pki.root);
        assert_eq!(replaced["configured"], false);
        assert_eq!(replaced["mailbox"], "sender@example.test");
        lease.unlock().unwrap();
    });
}
