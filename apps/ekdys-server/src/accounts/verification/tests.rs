use super::super::mail::{MailMessage, MailTransport, SubmissionError};
use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

const DEPLOYMENT: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const OTHER: &str = "2222222222222222222222222222222222222222222222222222222222222222";
fn secret(value: &str) -> Zeroizing<String> {
    Zeroizing::new(value.into())
}
#[derive(Default)]
struct Delivery {
    calls: usize,
    code: Zeroizing<String>,
    recipient: Zeroizing<String>,
    result: Option<SubmissionError>,
    cancel: Option<Arc<AtomicBool>>,
    panic: bool,
}
struct Transport(Arc<Mutex<Delivery>>);
impl MailTransport for Transport {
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
        let (result, panic) = {
            let mut delivery = self.0.lock().unwrap();
            delivery.calls += 1;
            let prefix = match message.subject() {
                "Ekdys 邮箱注册验证码" => "邮箱注册验证码：",
                "Ekdys 普通账号恢复验证码" => "普通账号恢复验证码：",
                _ => panic!("unexpected mail purpose"),
            };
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
            if let Some(cancel) = &delivery.cancel {
                cancel.store(true, Ordering::Release);
            }
            (delivery.result, delivery.panic)
        };
        assert!(!panic, "synthetic adapter unwind");
        result.map_or(Ok(()), Err)
    }
}
fn fixture() -> (EmailChallenges, VerificationMailer, Arc<Mutex<Delivery>>) {
    let delivery = Arc::new(Mutex::new(Delivery::default()));
    (
        EmailChallenges::new(DEPLOYMENT).unwrap(),
        VerificationMailer::with_transport(Transport(delivery.clone())),
        delivery,
    )
}

#[test]
fn uncertain_delivery_is_bound_consumed_once_and_cannot_cross_owner_or_deployment() {
    let (mut owner, mailer, delivery) = fixture();
    let cancel = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + LIFETIME, &cancel);
    delivery.lock().unwrap().result = Some(SubmissionError::Unknown);
    let issued = owner
        .issue(secret("Case+tag@EXAMPLE.test"), &mailer, &control)
        .unwrap();
    assert_eq!(issued.submission, Err(MailError::DeliveryUnknown));
    assert!(issued.expires <= Instant::now() + LIFETIME);
    assert!(matches!(
        owner.issue(secret("Case+tag@example.TEST"), &mailer, &control),
        Err(VerificationError::Limited)
    ));
    let code = delivery.lock().unwrap().code.clone();
    assert_eq!(
        delivery.lock().unwrap().recipient.as_str(),
        "Case+tag@example.test"
    );
    for deployment in [DEPLOYMENT, OTHER] {
        let mut other = EmailChallenges::new(deployment).unwrap();
        assert!(matches!(
            other.verify(
                issued.id,
                secret("Case+tag@example.test"),
                code.clone(),
                &control
            ),
            Err(VerificationError::Rejected)
        ));
    }
    // Local part case and aliases do not collapse to the same mailbox identity.
    assert!(matches!(
        owner.verify(
            issued.id,
            secret("case+tag@example.test"),
            code.clone(),
            &control
        ),
        Err(VerificationError::Rejected)
    ));
    let verified = owner
        .verify(
            issued.id,
            secret("Case+tag@example.TEST"),
            code.clone(),
            &control,
        )
        .unwrap();
    assert!(matches!(
        verified.into_recipient_for(&parse_hex(OTHER).unwrap(), &control),
        Err(VerificationError::Rejected)
    ));
    assert!(matches!(
        owner.verify(issued.id, secret("Case+tag@example.test"), code, &control),
        Err(VerificationError::Rejected)
    ));
    assert_eq!(delivery.lock().unwrap().calls, 1);
    let fresh = owner
        .issue(secret("fresh@example.test"), &mailer, &control)
        .unwrap();
    let code = delivery.lock().unwrap().code.clone();
    let verified = owner
        .verify(fresh.id, secret("fresh@example.test"), code, &control)
        .unwrap();
    assert_eq!(
        verified
            .into_recipient_for(&parse_hex(DEPLOYMENT).unwrap(), &control)
            .unwrap()
            .as_str(),
        "fresh@example.test"
    );
    assert!(
        owner
            .entries
            .iter()
            .all(|entry| entry.attempts == 0 && *entry.verifier == [0; 32])
    );
}

#[test]
fn guesses_expiry_and_send_check_capacity_are_bounded_then_fresh_work_recovers() {
    let (mut owner, mailer, delivery) = fixture();
    let cancel = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + LIFETIME, &cancel);
    let issued = owner
        .issue(secret("first@example.test"), &mailer, &control)
        .unwrap();
    let code = delivery.lock().unwrap().code.clone();
    for (address, guess) in [
        ("first@example.test", ""),
        ("bad\r\n@example.test", "12345678"),
        ("other@example.test", "12345678"),
        ("first@example.test", "123456789"),
        ("first@example.test", "abcdefgh"),
    ] {
        assert!(matches!(
            owner.verify(issued.id, secret(address), secret(guess), &control),
            Err(VerificationError::Rejected)
        ));
    }
    assert!(matches!(
        owner.verify(issued.id, secret("first@example.test"), code, &control),
        Err(VerificationError::Rejected)
    ));
    assert_eq!(owner.entries[0].attempts, 0);
    assert_eq!(*owner.entries[0].verifier, [0; 32]);
    for n in 1..MAX_SENDS {
        owner
            .issue(secret(&format!("m{n}@example.test")), &mailer, &control)
            .unwrap();
    }
    assert!(matches!(
        owner.issue(secret("extra@example.test"), &mailer, &control),
        Err(VerificationError::Limited)
    ));
    assert_eq!(delivery.lock().unwrap().calls, MAX_SENDS);
    while owner.checks.len() < MAX_CHECKS {
        assert!(matches!(
            owner.verify(
                ChallengeId([0; 16]),
                secret("first@example.test"),
                secret("12345678"),
                &control
            ),
            Err(VerificationError::Rejected)
        ));
    }
    assert!(matches!(
        owner.verify(
            issued.id,
            secret("first@example.test"),
            secret("12345678"),
            &control
        ),
        Err(VerificationError::Limited)
    ));
    // Move internal timestamps, without sleeping, extending a production budget
    // or changing any public caller clock/expiry API.
    let past = Instant::now() - LIFETIME;
    for entry in &mut owner.entries {
        entry.cooldown = Instant::now();
        entry.expires = past;
    }
    for times in [&mut owner.sends, &mut owner.checks] {
        for time in times {
            *time = past;
        }
    }
    assert!(matches!(
        owner.verify(
            issued.id,
            secret("first@example.test"),
            secret("12345678"),
            &control
        ),
        Err(VerificationError::Rejected)
    ));
    assert!(owner.entries.is_empty());
    let fresh = owner
        .issue(secret("first@example.test"), &mailer, &control)
        .unwrap();
    let verified = owner
        .verify(
            fresh.id,
            secret("first@example.test"),
            delivery.lock().unwrap().code.clone(),
            &control,
        )
        .unwrap();
    verified
        .into_recipient_for(&parse_hex(DEPLOYMENT).unwrap(), &control)
        .unwrap();
    let full = MAX_RECORDS;
    while owner.entries.len() < full {
        owner.entries.push(Entry {
            id: ChallengeId([0; 16]),
            mailbox: Zeroizing::new([0; 32]),
            verifier: Zeroizing::new([0; 32]),
            expires: Instant::now() + LIFETIME,
            cooldown: Instant::now() + LIFETIME,
            attempts: 0,
            purpose: Purpose::Registration,
            budget: None,
        });
    }
    assert!(matches!(
        owner.issue(secret("capacity@example.test"), &mailer, &control),
        Err(VerificationError::Limited)
    ));
    assert_eq!(owner.entries.len(), MAX_RECORDS);
}

#[test]
fn unavailable_unsent_cancelled_and_unwinding_transports_never_replay_or_activate() {
    let (mut owner, mailer, delivery) = fixture();
    let cancel = Arc::new(AtomicBool::new(false));
    let control = MailControl::new(Instant::now() + LIFETIME, &cancel);
    assert!(matches!(
        owner.issue(
            secret("first@example.test"),
            &VerificationMailer::default(),
            &control
        ),
        Err(VerificationError::Mail(MailError::Unavailable))
    ));
    assert!(owner.entries.is_empty() && owner.sends.is_empty());
    for (n, error) in [SubmissionError::Unavailable, SubmissionError::NotSubmitted]
        .into_iter()
        .enumerate()
    {
        delivery.lock().unwrap().result = Some(error);
        let address = format!("not-sent{n}@example.test");
        let issued = owner.issue(secret(&address), &mailer, &control).unwrap();
        assert!(issued.submission.is_err());
        assert!(matches!(
            owner.verify(
                issued.id,
                secret(&address),
                delivery.lock().unwrap().code.clone(),
                &control
            ),
            Err(VerificationError::Rejected)
        ));
        assert!(matches!(
            owner.issue(secret(&address), &mailer, &control),
            Err(VerificationError::Limited)
        ));
    }
    {
        let mut state = delivery.lock().unwrap();
        state.result = None;
        state.cancel = Some(cancel.clone());
    }
    let issued = owner
        .issue(secret("cancel@example.test"), &mailer, &control)
        .unwrap();
    assert_eq!(issued.submission, Err(MailError::DeliveryUnknown));
    assert!(matches!(
        owner.verify(
            issued.id,
            secret("cancel@example.test"),
            secret("12345678"),
            &control
        ),
        Err(VerificationError::Mail(MailError::Cancelled))
    ));
    cancel.store(false, Ordering::Release);
    owner
        .verify(
            issued.id,
            secret("cancel@example.test"),
            delivery.lock().unwrap().code.clone(),
            &control,
        )
        .unwrap();
    {
        let mut state = delivery.lock().unwrap();
        state.cancel = None;
        state.panic = true;
    }
    let before = owner.entries.len();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| owner.issue(
            secret("panic@example.test"),
            &mailer,
            &control
        )))
        .is_err()
    );
    assert_eq!(owner.entries.len(), before + 1);
    assert!(matches!(
        owner.issue(secret("panic@example.test"), &mailer, &control),
        Err(VerificationError::Limited)
    ));
    delivery.lock().unwrap().panic = false;
    let fresh = owner
        .issue(secret("recovered@example.test"), &mailer, &control)
        .unwrap();
    let mut verified = owner
        .verify(
            fresh.id,
            secret("recovered@example.test"),
            delivery.lock().unwrap().code.clone(),
            &control,
        )
        .unwrap();
    verified.expires = Instant::now();
    assert!(matches!(
        verified.into_recipient_for(&parse_hex(DEPLOYMENT).unwrap(), &control),
        Err(VerificationError::Rejected)
    ));
    assert_eq!(delivery.lock().unwrap().calls, 5);
}

#[test]
fn recovery_and_registration_share_quotas_but_never_share_proofs_or_bindings() {
    let (mut owner, mailer, delivery) = fixture();
    let cancel = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + LIFETIME, &cancel);
    let issued = owner
        .issue_recovery(secret("recovery@example.test"), [3; 32], &mailer, &control)
        .unwrap();
    let code = delivery.lock().unwrap().code.clone();
    assert!(matches!(
        owner.issue(secret("recovery@example.test"), &mailer, &control),
        Err(VerificationError::Limited)
    ));
    assert!(
        owner
            .verify(
                issued.id,
                secret("recovery@example.test"),
                code.clone(),
                &control
            )
            .is_err()
    );
    assert!(
        owner
            .verify_recovery(
                issued.id,
                secret("recovery@example.test"),
                code.clone(),
                [4; 32],
                &control
            )
            .is_err()
    );
    let mut proof = owner
        .verify_recovery(
            issued.id,
            secret("recovery@example.test"),
            code.clone(),
            [3; 32],
            &control,
        )
        .unwrap();
    assert!(
        proof
            .require_current(&parse_hex(OTHER).unwrap(), &[3; 32], &control)
            .is_err()
    );
    assert!(
        proof
            .require_current(&parse_hex(DEPLOYMENT).unwrap(), &[4; 32], &control)
            .is_err()
    );
    proof
        .require_current(&parse_hex(DEPLOYMENT).unwrap(), &[3; 32], &control)
        .unwrap();
    assert!(
        owner
            .verify_recovery(
                issued.id,
                secret("recovery@example.test"),
                code,
                [3; 32],
                &control
            )
            .is_err()
    );
    proof.expires = Instant::now();
    assert!(proof.require_delivery(&control).is_err());
    let issued = owner
        .issue(secret("registration@example.test"), &mailer, &control)
        .unwrap();
    let code = delivery.lock().unwrap().code.clone();
    for _ in 0..crate::accounts::mail::configuration::MailLimits::default().challenge_attempts {
        assert!(
            owner
                .verify_recovery(
                    issued.id,
                    secret("registration@example.test"),
                    code.clone(),
                    [3; 32],
                    &control
                )
                .is_err()
        );
    }
    assert!(
        owner
            .verify(
                issued.id,
                secret("registration@example.test"),
                code,
                &control
            )
            .is_err()
    );
    for n in 2..MAX_SENDS {
        owner
            .issue_recovery(
                secret(&format!("limited{n}@example.test")),
                [3; 32],
                &mailer,
                &control,
            )
            .unwrap();
    }
    assert!(matches!(
        owner.issue(secret("limited@example.test"), &mailer, &control),
        Err(VerificationError::Limited)
    ));
    assert_eq!(delivery.lock().unwrap().calls, MAX_SENDS);
}

#[test]
fn sender_without_explicit_verification_budget_refuses_before_any_submission() {
    struct Sender;
    impl MailTransport for Sender {
        fn submit(&self, _: MailMessage<'_>, _: &MailControl<'_>) -> Result<(), SubmissionError> {
            panic!("unqualified sender must not be used");
        }
    }
    let mut owner = EmailChallenges::new(DEPLOYMENT).unwrap();
    let mailer = VerificationMailer::with_transport(Sender);
    let cancel = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + LIFETIME, &cancel);
    assert!(matches!(
        owner.issue(secret("a@example.test"), &mailer, &control),
        Err(VerificationError::Budget(
            "mail_verification_budget_unavailable"
        ))
    ));
    assert!(owner.entries.is_empty());
    assert!(owner.sends.is_empty());
}
