use super::*;
use std::{
    sync::{Arc, atomic::AtomicUsize},
    time::Duration,
};

fn mail(expires: Instant) -> VerificationMail {
    VerificationMail::new(
        Zeroizing::new("Example+register@example.test".into()),
        Zeroizing::new("12345678".into()),
        expires,
    )
    .unwrap()
}
struct Transport {
    calls: Arc<AtomicUsize>,
    result: Result<(), SubmissionError>,
    cancel: Option<Arc<AtomicBool>>,
    original_deadline: Instant,
}
impl MailTransport for Transport {
    fn submit(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), SubmissionError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        assert!(control.check().is_ok());
        assert!(control.deadline() <= self.original_deadline);
        assert_eq!(message.recipient(), "Example+register@example.test");
        assert_eq!(message.subject(), "Ekdys 邮箱注册验证码");
        assert!(message.text().starts_with("邮箱注册验证码：12345678\n"));
        assert!(message.text().len() <= 192);
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Release);
        }
        self.result
    }
}

#[test]
fn interchangeable_providers_keep_deadline_cancellation_and_uncertain_submission() {
    let cancelled = Arc::new(AtomicBool::new(false));
    let deadline = Instant::now() + Duration::from_secs(60);
    let control = MailControl::new(deadline, &cancelled);
    assert_eq!(
        VerificationMailer::default().send(mail(deadline), &control),
        Err(MailError::Unavailable)
    );
    let calls = Arc::new(AtomicUsize::new(0));
    for (result, expected) in [
        (Ok(()), Ok(())),
        (
            Err(SubmissionError::Unavailable),
            Err(MailError::Unavailable),
        ),
        (Err(SubmissionError::NotSubmitted), Err(MailError::NotSent)),
        (
            Err(SubmissionError::Unknown),
            Err(MailError::DeliveryUnknown),
        ),
    ] {
        let mailer = VerificationMailer::with_transport(Transport {
            calls: calls.clone(),
            result,
            cancel: None,
            original_deadline: deadline,
        });
        let before = calls.load(Ordering::Relaxed);
        assert_eq!(
            mailer.send(mail(deadline - Duration::from_secs(10)), &control),
            expected
        );
        assert_eq!(calls.load(Ordering::Relaxed), before + 1);
        assert_eq!(
            mailer.send(mail(Instant::now()), &control),
            Err(MailError::Deadline)
        );
        cancelled.store(true, Ordering::Release);
        assert_eq!(
            mailer.send(mail(deadline), &control),
            Err(MailError::Cancelled)
        );
        assert_eq!(calls.load(Ordering::Relaxed), before + 1);
        cancelled.store(false, Ordering::Release);
    }
    for (result, expected) in [
        (Ok(()), MailError::DeliveryUnknown),
        (Err(SubmissionError::Unknown), MailError::DeliveryUnknown),
        (Err(SubmissionError::NotSubmitted), MailError::Cancelled),
    ] {
        let mailer = VerificationMailer::with_transport(Transport {
            calls: calls.clone(),
            result,
            cancel: Some(cancelled.clone()),
            original_deadline: deadline,
        });
        let shutdown = AtomicBool::new(false);
        let stopped = || cancelled.load(Ordering::Acquire);
        let supervised = MailControl::new(deadline, &shutdown).with_cancelled(&stopped);
        assert_eq!(mailer.send(mail(deadline), &supervised), Err(expected));
        assert_eq!(
            mailer.send(mail(deadline), &supervised),
            Err(MailError::Cancelled)
        );
        cancelled.store(false, Ordering::Release);
    }
    let resumed = VerificationMailer::with_transport(Transport {
        calls: calls.clone(),
        result: Ok(()),
        cancel: None,
        original_deadline: deadline,
    });
    assert_eq!(resumed.send(mail(deadline), &control), Ok(()));
    assert_eq!(calls.load(Ordering::Relaxed), 8);
}

#[test]
fn bounded_registration_input_rejects_header_injection_and_preserves_mailbox_spelling() {
    let expires = Instant::now() + Duration::from_secs(60);
    for value in [
        "",
        "a",
        "a@",
        "@example.test",
        "a..b@example.test",
        ".a@example.test",
        "a.@example.test",
        "a@example..test",
        "a@-example.test",
        "a@example-.test",
        "a@x@y.test",
        "用户@example.test",
        "a@例子.test",
        "Name <a@example.test>",
        "a@example.test\r\nBcc:other@example.test",
        "a@example.test,other@example.test",
        "a@[127.0.0.1]",
    ] {
        assert_eq!(
            VerificationMail::new(
                Zeroizing::new(value.into()),
                Zeroizing::new("123456".into()),
                expires
            )
            .err(),
            Some(MailError::InvalidRecipient)
        );
    }
    for value in ["", "12345", "12345678901", "12345x", "123456\r\n"] {
        assert_eq!(
            VerificationMail::new(
                Zeroizing::new("a@example.test".into()),
                Zeroizing::new(value.into()),
                expires
            )
            .err(),
            Some(MailError::InvalidCode)
        );
    }
    for value in [
        format!("{}@example.test", "a".repeat(65)),
        format!("a@{}.test", "x".repeat(64)),
        format!(
            "a@{}.{}.{}.{}.test",
            "x".repeat(63),
            "x".repeat(63),
            "x".repeat(63),
            "x".repeat(63)
        ),
    ] {
        assert_eq!(
            VerificationMail::new(
                Zeroizing::new(value),
                Zeroizing::new("123456".into()),
                expires
            )
            .err(),
            Some(MailError::InvalidRecipient)
        );
    }
    assert_eq!(
        mail(expires).recipient.as_str(),
        "Example+register@example.test"
    );
}
