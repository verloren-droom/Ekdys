use super::*;
mod current;
use crate::accounts::{
    AccountKey, AdministratorPlan, RecoveryKey,
    mail::{MailError, VerificationMail},
    verification::EmailChallenges,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

struct Fixture {
    directory: PathBuf,
    admin: PathBuf,
    path: PathBuf,
    roots: Vec<u8>,
    administrator: serde_json::Value,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let directory = std::env::temp_dir().join(format!(
            "ekdys-mail-budget-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        for name in ["admin", "mail"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(directory.join(name))
                .unwrap();
        }
        let admin = directory.join("admin/record.enc");
        let path = directory.join("mail/record.enc");
        let signer = Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap();
        let mut message = b"Ekdys administrator recovery enrollment\0\x01".to_vec();
        message.extend_from_slice(&[0xaa; 32]);
        message.extend_from_slice(signer.public_key().as_ref());
        let proof = signer.sign(&message);
        let mut delivery = Zeroizing::new(Vec::new());
        AdministratorPlan::new(&"a".repeat(64), None)
            .unwrap()
            .initialize(
                &admin,
                AccountKey::new(Zeroizing::new([13; 32])).unwrap(),
                RecoveryKey::new(&encode_hex(signer.public_key().as_ref())).unwrap(),
                proof.as_ref().try_into().unwrap(),
                &|| Ok(()),
            )
            .unwrap()
            .deliver(&mut *delivery)
            .unwrap();
        Self {
            directory,
            admin,
            path,
            roots: super::super::smtp::tests::pki().0,
            administrator: serde_json::from_slice(&delivery).unwrap(),
        }
    }
    fn login(&self) -> AdministratorSession {
        AdministratorPlan::new(&"a".repeat(64), self.administrator["recordHash"].as_str())
            .unwrap()
            .login(
                &self.admin,
                AccountKey::new(Zeroizing::new([13; 32])).unwrap(),
                self.administrator["password"].as_str().unwrap(),
                Instant::now(),
                &|| Ok(()),
            )
            .unwrap()
    }
    fn configure(&self, expected: Option<&str>) -> String {
        let mut session = self.login();
        let candidate = session
            .prepare_mail_configuration(
                &self.path,
                expected,
                key(),
                payload(),
                &self.roots,
                &|| Ok(()),
            )
            .unwrap();
        let hash = candidate.record_hash().to_owned();
        candidate.commit(&hash).unwrap();
        hash
    }
    fn selected(&self, hash: &str, probe: Probe) -> VerificationMailer {
        let selected = load_selected(
            &self.path,
            &"a".repeat(64),
            hash,
            key(),
            &self.roots,
            &|| Ok(()),
        )
        .unwrap();
        selected.runtime.lock().unwrap().as_mut().unwrap().transport = Box::new(probe);
        VerificationMailer::with_transport(selected)
    }
    fn budget(&self) -> PathBuf {
        super::super::budget::path(&self.path).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).unwrap();
    }
}
fn key() -> MailConfigurationKey {
    MailConfigurationKey::new(Zeroizing::new([21; 32])).unwrap()
}
fn payload() -> Zeroizing<Vec<u8>> {
    Zeroizing::new(br#"{"smtp":{"version":1,"host":"smtp.example.test","address":"8.8.8.8","port":465},"mailbox":"sender@example.test","authorization":"synthetic-app-password"}"#.to_vec())
}
#[derive(Clone)]
struct Probe {
    calls: Arc<AtomicUsize>,
    code: Arc<std::sync::Mutex<Zeroizing<String>>>,
    result: Result<(), SubmissionError>,
    cancelled: Option<Arc<AtomicBool>>,
    damage: Option<PathBuf>,
}
impl Probe {
    fn new(result: Result<(), SubmissionError>) -> Self {
        Self {
            calls: Arc::new(AtomicUsize::new(0)),
            code: Arc::new(std::sync::Mutex::new(Zeroizing::new(String::new()))),
            result,
            cancelled: None,
            damage: None,
        }
    }
}
impl MailTransport for Probe {
    fn submit(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), SubmissionError> {
        control.check().unwrap();
        self.calls.fetch_add(1, Ordering::Relaxed);
        *self.code.lock().unwrap() = Zeroizing::new(
            message
                .text()
                .split_once('：')
                .unwrap()
                .1
                .split_once('\n')
                .unwrap()
                .0
                .to_owned(),
        );
        if let Some(cancelled) = &self.cancelled {
            cancelled.store(true, Ordering::Release);
        }
        if let Some(path) = &self.damage {
            fs::write(path, b"corrupt").unwrap();
        }
        self.result
    }
}
fn send(
    mailer: &VerificationMailer,
    recipient: &str,
    cancelled: &AtomicBool,
) -> Result<(), MailError> {
    let deadline = Instant::now() + Duration::from_secs(10);
    mailer.send(
        VerificationMail::new(
            Zeroizing::new(recipient.into()),
            Zeroizing::new("12345678".into()),
            deadline,
        )
        .unwrap(),
        &MailControl::new(deadline, cancelled),
    )
}

#[test]
fn selected_sender_reserves_before_delivery_across_reopens_and_configuration_updates() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let cancelled = AtomicBool::new(false);
    let before = fs::read(f.budget()).unwrap();
    let mut calls = Vec::new();
    for (i, result) in [
        Ok(()),
        Err(SubmissionError::Unknown),
        Err(SubmissionError::NotSubmitted),
        Err(SubmissionError::Unavailable),
    ]
    .into_iter()
    .enumerate()
    {
        let probe = Probe::new(result);
        let mailer = f.selected(&hash, probe.clone());
        let recipient = format!("u{i}@EXAMPLE.test");
        let expected = match result {
            Ok(()) => Ok(()),
            Err(SubmissionError::Unknown) => Err(MailError::DeliveryUnknown),
            Err(SubmissionError::NotSubmitted) => Err(MailError::NotSent),
            Err(SubmissionError::Unavailable) => Err(MailError::Unavailable),
        };
        assert_eq!(send(&mailer, &recipient, &cancelled), expected);
        drop(mailer);
        let reopened = f.selected(&hash, probe.clone());
        assert_eq!(
            send(&reopened, &recipient.to_lowercase(), &cancelled),
            Err(MailError::NotSent)
        );
        assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
        calls.push(probe);
    }
    let used = fs::read(f.budget()).unwrap();
    assert_ne!(before, used);
    assert_eq!(used.len(), super::super::budget::CIPHERTEXT_CHARS);
    assert_eq!(
        fs::metadata(f.budget()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let next = f.configure(Some(&hash));
    assert_eq!(fs::read(f.budget()).unwrap(), used);
    let probe = Probe::new(Ok(()));
    let mailer = f.selected(&next, probe.clone());
    for i in 4..8 {
        assert_eq!(
            send(&mailer, &format!("u{i}@example.test"), &cancelled),
            Ok(())
        );
    }
    assert_eq!(
        send(&mailer, "u8@example.test", &cancelled),
        Err(MailError::NotSent)
    );
    assert_eq!(
        send(&mailer, "u0@example.test", &cancelled),
        Err(MailError::NotSent)
    );
    assert_eq!(probe.calls.load(Ordering::Relaxed), 4);
    for sentinel in [b"example.test".as_slice(), b"12345678"] {
        assert!(!used.windows(sentinel.len()).any(|v| v == sentinel));
    }
}

#[test]
fn recovery_and_registration_share_durable_sends_after_challenge_owner_recreation() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let probe = Probe::new(Ok(()));
    let mailer = f.selected(&hash, probe.clone());
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(10), &cancelled);
    let mut challenges = EmailChallenges::new(&"a".repeat(64)).unwrap();
    assert!(
        challenges
            .issue(
                Zeroizing::new("same@example.test".into()),
                &mailer,
                &control
            )
            .unwrap()
            .submission
            .is_ok()
    );
    drop(challenges);
    drop(mailer);
    let mailer = f.selected(&hash, probe.clone());
    let mut challenges = EmailChallenges::new(&"a".repeat(64)).unwrap();
    assert_eq!(
        challenges
            .issue_recovery(
                Zeroizing::new("same@EXAMPLE.test".into()),
                [5; 32],
                &mailer,
                &control
            )
            .unwrap()
            .submission,
        Err(MailError::NotSent)
    );
    assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
    assert!(
        challenges
            .issue_recovery(
                Zeroizing::new("other@example.test".into()),
                [5; 32],
                &mailer,
                &control
            )
            .unwrap()
            .submission
            .is_ok()
    );
}

#[test]
fn cancelled_and_damaged_delivery_never_refund_or_revive_selected_credentials() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut probe = Probe::new(Ok(()));
    probe.cancelled = Some(cancelled.clone());
    let mailer = f.selected(&hash, probe.clone());
    assert_eq!(
        send(&mailer, "cancel@example.test", &cancelled),
        Err(MailError::DeliveryUnknown)
    );
    cancelled.store(false, Ordering::Release);
    assert_eq!(
        send(&mailer, "cancel@example.test", &cancelled),
        Err(MailError::Unavailable)
    );
    let reopened = f.selected(&hash, Probe::new(Ok(())));
    assert_eq!(
        send(&reopened, "cancel@example.test", &cancelled),
        Err(MailError::NotSent)
    );
    let saved = fs::read(f.budget()).unwrap();
    let mut damage = Probe::new(Ok(()));
    damage.damage = Some(f.budget());
    let damaged = f.selected(&hash, damage.clone());
    assert_eq!(
        send(&damaged, "damage@example.test", &cancelled),
        Err(MailError::DeliveryUnknown)
    );
    fs::write(f.budget(), saved).unwrap();
    assert_eq!(
        send(&damaged, "new@example.test", &cancelled),
        Err(MailError::Unavailable)
    );
    assert_eq!(damage.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn interrupted_initialization_explicitly_finishes_only_unused_staging_and_never_rebuilds_active_budget()
 {
    for after_budget in [false, true] {
        let f = Fixture::new();
        let mut session = f.login();
        let stop = || {
            if f.path.exists() && (f.budget().exists() == after_budget) {
                return Err("synthetic_interruption");
            }
            Ok(())
        };
        let candidate = session
            .prepare_mail_configuration(&f.path, None, key(), payload(), &f.roots, &stop)
            .unwrap();
        let active = candidate.record_hash().to_owned();
        let pending = candidate.initialization_hash().unwrap();
        assert_eq!(
            candidate.commit(&active).err(),
            Some("mail_configuration_unknown")
        );
        assert!(
            load_mailer(&f.path, &"a".repeat(64), &pending, key(), &f.roots, &|| Ok(
                ()
            ))
            .is_err()
        );
        let before = fs::read(&f.path).unwrap();
        let mut session = f.login();
        assert!(
            session
                .finish_mail_initialization(&f.path, &"0".repeat(64), key(), &f.roots, &|| Ok(()))
                .is_err()
        );
        assert_eq!(fs::read(&f.path).unwrap(), before);
        let mut session = f.login();
        let next = session
            .finish_mail_initialization(&f.path, &pending, key(), &f.roots, &|| Ok(()))
            .unwrap();
        assert!(load_mailer(&f.path, &"a".repeat(64), &next, key(), &f.roots, &|| Ok(())).is_ok());
        fs::remove_file(f.budget()).unwrap();
        let mut session = f.login();
        assert!(
            session
                .finish_mail_initialization(&f.path, &next, key(), &f.roots, &|| Ok(()))
                .is_err()
        );
        assert!(!f.budget().exists());
        assert!(
            session
                .prepare_mail_configuration(
                    &f.path,
                    Some(&next),
                    key(),
                    payload(),
                    &f.roots,
                    &|| Ok(())
                )
                .is_err()
        );
    }
}

#[test]
fn missing_corrupt_or_foreign_budget_blocks_delivery_and_retired_sender_stays_closed() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let other = Fixture::new();
    other.configure(None);
    let saved = fs::read(f.budget()).unwrap();
    let cancelled = AtomicBool::new(false);
    for replacement in [
        None,
        Some(b"corrupt".to_vec()),
        Some(fs::read(other.budget()).unwrap()),
    ] {
        let probe = Probe::new(Ok(()));
        let mailer = f.selected(&hash, probe.clone());
        if let Some(bytes) = replacement {
            fs::write(f.budget(), bytes).unwrap();
        } else {
            fs::remove_file(f.budget()).unwrap();
        }
        assert_eq!(
            send(&mailer, "blocked@example.test", &cancelled),
            Err(MailError::NotSent)
        );
        assert!(load_mailer(&f.path, &"a".repeat(64), &hash, key(), &f.roots, &|| Ok(())).is_err());
        fs::write(f.budget(), &saved).unwrap();
        fs::set_permissions(f.budget(), fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            send(&mailer, "blocked@example.test", &cancelled),
            Err(MailError::Unavailable)
        );
        assert_eq!(probe.calls.load(Ordering::Relaxed), 0);
    }
    let probe = Probe::new(Ok(()));
    assert_eq!(
        send(&f.selected(&hash, probe), "legal@example.test", &cancelled),
        Ok(())
    );
}

#[test]
fn independent_selected_senders_cannot_race_the_same_mailbox_reservation() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let probe = Probe::new(Ok(()));
    let senders = [
        f.selected(&hash, probe.clone()),
        f.selected(&hash, probe.clone()),
    ];
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let outcomes: Vec<_> = senders
        .into_iter()
        .map(|mailer| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                send(&mailer, "race@example.test", &AtomicBool::new(false))
            })
        })
        .collect();
    let results: Vec<_> = outcomes.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
    let mailer = f.selected(&hash, probe.clone());
    assert_eq!(
        send(&mailer, "race@example.test", &AtomicBool::new(false)),
        Err(MailError::NotSent)
    );
    assert_eq!(
        send(&mailer, "legal@example.test", &AtomicBool::new(false)),
        Ok(())
    );
}

#[test]
fn separate_processes_keep_mail_reservations_after_their_sender_exits() {
    let f = Fixture::new();
    let hash = f.configure(None);
    for mode in ["first", "reopened"] {
        // Only disposable fixture path and public selection cross argv/env;
        // the child uses the same fixed synthetic key as this test fixture.
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "accounts::mail::configuration::tests::synthetic_send_budget_process",
                "--ignored",
                "--exact",
            ])
            .env("EKDYS_SYNTHETIC_MAIL_PATH", &f.path)
            .env("EKDYS_SYNTHETIC_MAIL_HASH", &hash)
            .env("EKDYS_SYNTHETIC_MAIL_MODE", mode)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("synthetic mail budget child deadline");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(status.success());
    }
}

#[test]
#[ignore = "only the bounded parent supplies a disposable public fixture selection"]
fn synthetic_send_budget_process() {
    let Some(path) = std::env::var_os("EKDYS_SYNTHETIC_MAIL_PATH") else {
        return;
    };
    let path = PathBuf::from(path);
    let hash = std::env::var("EKDYS_SYNTHETIC_MAIL_HASH").unwrap();
    let roots = super::super::smtp::tests::pki().0;
    let selected = load_selected(&path, &"a".repeat(64), &hash, key(), &roots, &|| Ok(())).unwrap();
    let probe = Probe::new(Ok(()));
    selected.runtime.lock().unwrap().as_mut().unwrap().transport = Box::new(probe.clone());
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(10), &cancelled);
    let tag = selected
        .verification_mailbox(&[0xaa; 32], "process@example.test", &control)
        .unwrap();
    if std::env::var("EKDYS_SYNTHETIC_MAIL_MODE").unwrap() == "first" {
        for _ in 0..5 {
            selected.reserve_verification(&tag, &control).unwrap();
        }
    } else {
        assert_eq!(
            selected.reserve_verification(&tag, &control),
            Err("mail_verification_limited")
        );
        let other = selected
            .verification_mailbox(&[0xaa; 32], "legal@example.test", &control)
            .unwrap();
        selected.reserve_verification(&other, &control).unwrap();
    }
    let mailer = VerificationMailer::with_transport(selected);
    if std::env::var("EKDYS_SYNTHETIC_MAIL_MODE").unwrap() == "first" {
        assert_eq!(send(&mailer, "process@example.test", &cancelled), Ok(()));
    } else {
        assert_eq!(
            send(&mailer, "process@EXAMPLE.test", &cancelled),
            Err(MailError::NotSent)
        );
        assert_eq!(send(&mailer, "legal@example.test", &cancelled), Ok(()));
    }
    assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
}

#[test]
#[ignore = "real 60s durable mail window; run separately from fixed native storage plan"]
fn real_send_window_reopens_without_refunding_mailbox_cooldown() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let probe = Probe::new(Ok(()));
    let cancelled = AtomicBool::new(false);
    let mailer = f.selected(&hash, probe.clone());
    for i in 0..8 {
        assert_eq!(
            send(&mailer, &format!("window{i}@example.test"), &cancelled),
            Ok(())
        );
    }
    assert_eq!(
        send(&mailer, "ninth@example.test", &cancelled),
        Err(MailError::NotSent)
    );
    drop(mailer);
    std::thread::sleep(Duration::from_millis(60_100));
    let reopened = f.selected(&hash, probe.clone());
    assert_eq!(
        send(&reopened, "window0@EXAMPLE.test", &cancelled),
        Err(MailError::NotSent)
    );
    assert_eq!(send(&reopened, "ninth@example.test", &cancelled), Ok(()));
    assert_eq!(probe.calls.load(Ordering::Relaxed), 9);
}

#[test]
fn durable_verification_uses_original_recipient_for_wrong_purpose_mailbox_malformed_and_success() {
    use crate::accounts::verification::VerificationError;
    let f = Fixture::new();
    let hash = f.configure(None);
    let probe = Probe::new(Ok(()));
    let mailer = f.selected(&hash, probe.clone());
    let cancel = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(30), &cancel);
    let mut challenges = EmailChallenges::new(&"a".repeat(64)).unwrap();
    let issued = challenges
        .issue(
            Zeroizing::new("Original@EXAMPLE.test".into()),
            &mailer,
            &control,
        )
        .unwrap();
    let code = probe.code.lock().unwrap().clone();
    let before = fs::read(f.budget()).unwrap();
    assert!(matches!(
        challenges.verify_recovery(
            issued.id,
            Zeroizing::new("Original@example.test".into()),
            code.clone(),
            [9; 32],
            &control
        ),
        Err(VerificationError::Rejected)
    ));
    assert!(matches!(
        challenges.verify(
            issued.id,
            Zeroizing::new("wrong@example.test".into()),
            code.clone(),
            &control
        ),
        Err(VerificationError::Rejected)
    ));
    assert!(matches!(
        challenges.verify(
            issued.id,
            Zeroizing::new("bad\r\n@example.test".into()),
            Zeroizing::new("bad".into()),
            &control
        ),
        Err(VerificationError::Rejected)
    ));
    assert_ne!(fs::read(f.budget()).unwrap(), before);
    challenges
        .verify(
            issued.id,
            Zeroizing::new("Original@example.test".into()),
            code,
            &control,
        )
        .unwrap();
    let used = fs::read(f.budget()).unwrap();
    assert!(matches!(
        challenges.verify(
            issued.id,
            Zeroizing::new("Original@example.test".into()),
            Zeroizing::new("12345678".into()),
            &control
        ),
        Err(VerificationError::Rejected)
    ));
    assert_eq!(fs::read(f.budget()).unwrap(), used);
    drop(challenges);
    drop(mailer);
    let reopened =
        load_selected(&f.path, &"a".repeat(64), &hash, key(), &f.roots, &|| Ok(())).unwrap();
    let tag = reopened
        .verification_mailbox(&[0xaa; 32], "Original@example.test", &control)
        .unwrap();
    reopened.reserve_verification(&tag, &control).unwrap();
    assert_eq!(
        reopened.reserve_verification(&tag, &control),
        Err("mail_verification_limited")
    );
    let other = reopened
        .verification_mailbox(&[0xaa; 32], "wrong@example.test", &control)
        .unwrap();
    reopened.reserve_verification(&other, &control).unwrap();
    assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn encrypted_limits_update_keeps_credentials_usage_and_invalidates_original_challenge_adapter() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let probe = Probe::new(Ok(()));
    let mailer = f.selected(&hash, probe.clone());
    let cancel = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(30), &cancel);
    let mut owner = EmailChallenges::new(&"a".repeat(64)).unwrap();
    let issued = owner
        .issue(Zeroizing::new("old@example.test".into()), &mailer, &control)
        .unwrap();
    let code = probe.code.lock().unwrap().clone();
    let used = fs::read(f.budget()).unwrap();
    let mut session = f.login();
    let limits = MailLimits {
        sends_per_window: 1,
        challenge_lifetime_seconds: 60,
        challenge_attempts: 2,
        ..MailLimits::default()
    };
    let candidate = session
        .prepare_mail_limits(&f.path, &hash, key(), limits, &f.roots, &|| Ok(()))
        .unwrap();
    assert_eq!(
        candidate.commit(&"0".repeat(64)).err(),
        Some("mail_configuration_confirmation")
    );
    assert_eq!(fs::read(f.budget()).unwrap(), used);
    let check = || Ok(());
    let candidate = session
        .prepare_mail_limits(&f.path, &hash, key(), limits, &f.roots, &check)
        .unwrap();
    let next = candidate.record_hash().to_owned();
    candidate.commit(&next).unwrap();
    assert_eq!(fs::read(f.budget()).unwrap(), used);
    assert_eq!(
        session
            .mail_limits(&f.path, &next, &key(), &f.roots, &check)
            .unwrap(),
        limits
    );
    assert!(matches!(
        owner.verify(
            issued.id,
            Zeroizing::new("old@example.test".into()),
            code,
            &control
        ),
        Err(crate::accounts::verification::VerificationError::Budget(
            "mail_configuration_changed"
        ))
    ));
    let selected = load_selected(&f.path, &"a".repeat(64), &next, key(), &f.roots, &check).unwrap();
    assert_eq!(selected.limits, limits);
    assert!(selected.runtime.lock().unwrap().is_some());
    assert_eq!(
        send(
            &VerificationMailer::with_transport(selected),
            "new@example.test",
            &cancel
        ),
        Err(MailError::NotSent)
    );
    assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn verification_budget_failure_produces_no_proof_and_restoring_file_cannot_revive_adapter() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let probe = Probe::new(Ok(()));
    let mailer = f.selected(&hash, probe.clone());
    let cancel = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(30), &cancel);
    let mut owner = EmailChallenges::new(&"a".repeat(64)).unwrap();
    let issued = owner
        .issue(
            Zeroizing::new("victim@example.test".into()),
            &mailer,
            &control,
        )
        .unwrap();
    let code = probe.code.lock().unwrap().clone();
    let saved = fs::read(f.budget()).unwrap();
    fs::write(f.budget(), b"broken").unwrap();
    let result = owner.verify(
        issued.id,
        Zeroizing::new("victim@example.test".into()),
        code,
        &control,
    );
    assert!(matches!(
        result,
        Err(crate::accounts::verification::VerificationError::Budget(_))
    ));
    fs::write(f.budget(), &saved).unwrap();
    assert_eq!(
        send(&mailer, "other@example.test", &cancel),
        Err(MailError::Unavailable)
    );
    assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn selected_custom_challenge_lifetime_and_attempts_apply_before_issue_and_share_durable_limits() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let mut session = f.login();
    let limits = MailLimits {
        challenge_lifetime_seconds: 60,
        challenge_attempts: 2,
        ..MailLimits::default()
    };
    let check = || Ok(());
    let candidate = session
        .prepare_mail_limits(&f.path, &hash, key(), limits, &f.roots, &check)
        .unwrap();
    let hash = candidate.record_hash().to_owned();
    candidate.commit(&hash).unwrap();
    let probe = Probe::new(Ok(()));
    let mailer = f.selected(&hash, probe.clone());
    let cancel = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(30), &cancel);
    let mut owner = EmailChallenges::new(&"a".repeat(64)).unwrap();
    let issued = owner
        .issue(
            Zeroizing::new("custom@example.test".into()),
            &mailer,
            &control,
        )
        .unwrap();
    assert!(issued.expires <= Instant::now() + Duration::from_secs(60));
    let code = probe.code.lock().unwrap().clone();
    for _ in 0..2 {
        assert!(
            owner
                .verify(
                    issued.id,
                    Zeroizing::new("custom@example.test".into()),
                    Zeroizing::new("bad".into()),
                    &control
                )
                .is_err()
        );
    }
    let used = fs::read(f.budget()).unwrap();
    assert!(
        owner
            .verify(
                issued.id,
                Zeroizing::new("custom@example.test".into()),
                code,
                &control
            )
            .is_err()
    );
    assert_eq!(fs::read(f.budget()).unwrap(), used);
}

#[test]
fn invalid_or_incomplete_limits_are_rejected_before_any_configuration_or_budget_write() {
    let f = Fixture::new();
    let hash = f.configure(None);
    let original = fs::read(&f.path).unwrap();
    let budget = fs::read(f.budget()).unwrap();
    for (field, value, expected) in [
        ("sends_per_window", 0, "mail_limits_sends_invalid"),
        (
            "verifications_per_window",
            65,
            "mail_limits_verifications_invalid",
        ),
        (
            "verifications_per_mailbox",
            6,
            "mail_limits_mailbox_invalid",
        ),
        ("send_window_seconds", 59, "mail_limits_send_window_invalid"),
        (
            "mailbox_cooldown_seconds",
            301,
            "mail_limits_cooldown_invalid",
        ),
        (
            "verification_window_seconds",
            59,
            "mail_limits_verification_window_invalid",
        ),
        (
            "challenge_lifetime_seconds",
            301,
            "mail_limits_lifetime_invalid",
        ),
        ("challenge_attempts", 0, "mail_limits_attempts_invalid"),
    ] {
        let mut settings: serde_json::Value = serde_json::from_slice(&payload()).unwrap();
        settings["limits"] = serde_json::to_value(MailLimits::default()).unwrap();
        settings["limits"][field] = value.into();
        let mut session = f.login();
        assert_eq!(
            session
                .prepare_mail_configuration(
                    &f.path,
                    Some(&hash),
                    key(),
                    Zeroizing::new(serde_json::to_vec(&settings).unwrap()),
                    &f.roots,
                    &|| Ok(())
                )
                .err(),
            Some(expected)
        );
        assert_eq!(fs::read(&f.path).unwrap(), original);
        assert_eq!(fs::read(f.budget()).unwrap(), budget);
    }
    for limits in [
        serde_json::json!({"challenge_attempts": 1}),
        serde_json::json!({"unexpected": true}),
    ] {
        let mut settings: serde_json::Value = serde_json::from_slice(&payload()).unwrap();
        settings["limits"] = limits;
        let mut session = f.login();
        assert_eq!(
            session
                .prepare_mail_configuration(
                    &f.path,
                    Some(&hash),
                    key(),
                    Zeroizing::new(serde_json::to_vec(&settings).unwrap()),
                    &f.roots,
                    &|| Ok(())
                )
                .err(),
            Some("mail_configuration_invalid")
        );
        assert_eq!(fs::read(&f.path).unwrap(), original);
        assert_eq!(fs::read(f.budget()).unwrap(), budget);
    }
}
