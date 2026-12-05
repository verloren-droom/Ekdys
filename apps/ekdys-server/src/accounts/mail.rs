//! Replaceable, trusted delivery boundary for purpose-bound email codes.
//!
//! Challenge creation, quotas, encrypted verification and account activation stay
//! with the account owner. No transport is configured by default. A successful
//! submission means provider acceptance, never mailbox ownership or login.
use ekdys_peer::account::registration::{MAIL_CODE, MailTemplate};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use zeroize::Zeroizing;

mod administrator;
pub(crate) mod budget;
pub mod configuration;
pub mod smtp;

/// Fixed, content-free failures. Never propagate a provider's raw response/error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailError {
    InvalidRecipient,
    InvalidCode,
    Unavailable,
    Deadline,
    Cancelled,
    NotSent,
    DeliveryUnknown,
}

/// The caller owns expiry and challenge state. Consuming this input prevents
/// this facade from implicitly replaying a code after an ambiguous submission.
pub struct VerificationMail {
    recipient: Recipient,
    code: Zeroizing<String>,
    expires: Instant,
    purpose: MailPurpose,
}
#[derive(Clone, Copy)]
pub(super) enum MailPurpose {
    Registration,
    Recovery,
    EmailChange,
}
impl MailPurpose {
    pub(super) fn template(self) -> (&'static str, &'static str) {
        match self {
            Self::Registration => (
                "Ekdys 邮箱注册验证码",
                "邮箱注册验证码：{{code}}\n仅用于本次Ekdys邮箱注册，请在有效期内完成验证。请勿向他人透露验证码。\n",
            ),
            Self::Recovery => (
                "Ekdys 普通账号恢复验证码",
                "普通账号恢复验证码：{{code}}\n仅用于本次Ekdys普通账号恢复，确认后将撤销旧密码及全部设备，请在有效期内完成验证。请勿向他人透露验证码。\n",
            ),
            Self::EmailChange => (
                "Ekdys 更换邮箱验证码",
                "更换邮箱验证码：{{code}}\n仅用于本次Ekdys本人更换邮箱，确认后将撤销旧密码及全部设备，请在有效期内完成验证。请勿向他人透露验证码。\n",
            ),
        }
    }
}
impl VerificationMail {
    pub fn new(
        recipient: Zeroizing<String>,
        code: Zeroizing<String>,
        expires: Instant,
    ) -> Result<Self, MailError> {
        let recipient = Recipient::new(recipient)?;
        if !(6..=10).contains(&code.len()) || !code.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(MailError::InvalidCode);
        }
        Ok(Self {
            recipient,
            code,
            expires,
            purpose: MailPurpose::Registration,
        })
    }

    // Only the account challenge owner supplies an already validated recipient
    // and its purpose-specific random code; no second address/code parser.
    pub(super) fn from_challenge(
        recipient: Recipient,
        code: Zeroizing<String>,
        expires: Instant,
        purpose: MailPurpose,
    ) -> Self {
        Self {
            recipient,
            code,
            expires,
            purpose,
        }
    }
}

/// Validated once, owned until delivery. Mail input preserves spelling; only
/// verification canonicalizes the DNS domain, never the local part or aliases.
pub(super) struct Recipient(Zeroizing<String>);
impl Recipient {
    pub(super) fn new(value: Zeroizing<String>) -> Result<Self, MailError> {
        if !valid_recipient(&value) {
            return Err(MailError::InvalidRecipient);
        }
        Ok(Self(value))
    }
    pub(super) fn canonicalize_domain(&mut self) {
        let domain = self.0.find('@').expect("validated recipient has @") + 1;
        self.0[domain..].make_ascii_lowercase();
    }
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
    pub(super) fn into_secret(self) -> Zeroizing<String> {
        self.0
    }
}

/// Borrow the original cancellation and absolute deadline; adapters must use it
/// for bounded I/O and recheck before secret submission and after responses.
pub struct MailControl<'a> {
    deadline: Instant,
    cancelled: &'a AtomicBool,
    external_cancelled: Option<&'a (dyn Fn() -> bool + Sync)>,
}
impl<'a> MailControl<'a> {
    pub fn new(deadline: Instant, cancelled: &'a AtomicBool) -> Self {
        Self {
            deadline,
            cancelled,
            external_cancelled: None,
        }
    }
    pub fn deadline(&self) -> Instant {
        self.deadline
    }
    pub(super) fn until(&self, deadline: Instant) -> MailControl<'a> {
        Self {
            deadline: self.deadline.min(deadline),
            cancelled: self.cancelled,
            external_cancelled: self.external_cancelled,
        }
    }
    pub fn with_cancelled(mut self, cancelled: &'a (dyn Fn() -> bool + Sync)) -> Self {
        self.external_cancelled = Some(cancelled);
        self
    }
    pub fn check(&self) -> Result<(), MailError> {
        if self.cancelled.load(Ordering::Acquire)
            || self.external_cancelled.is_some_and(|cancelled| cancelled())
        {
            return Err(MailError::Cancelled);
        }
        if Instant::now() >= self.deadline {
            return Err(MailError::Deadline);
        }
        Ok(())
    }
}

/// Ephemeral structured content, never raw SMTP headers. Reading these fields
/// is restricted to the trusted transport; it must clear any copies it creates.
pub struct MailMessage<'a> {
    recipient: &'a str,
    subject: &'a str,
    text: &'a str,
}
impl MailMessage<'_> {
    pub fn recipient(&self) -> &str {
        self.recipient
    }
    pub fn subject(&self) -> &str {
        self.subject
    }
    pub fn text(&self) -> &str {
        self.text
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmissionError {
    Unavailable,
    NotSubmitted,
    Unknown,
}

/// A trusted Rust deployment adapter, not a plugin API. Implementations must
/// authenticate and encrypt transport, verify peers, bound I/O/response buffers,
/// protect credentials and finish owned resources before returning. No plaintext
/// fallback, retries, queues or logging of recipients/codes are permitted here.
/// Returning Ok only certifies explicit provider acceptance, not inbox delivery.
pub trait MailTransport: Send + Sync {
    fn smtp_sender(&self) -> Option<(&str, &smtp::SmtpPlan, bool)> {
        None
    }

    fn submit_as(
        &self,
        _message: MailMessage<'_>,
        _control: &MailControl<'_>,
        _credentials: &smtp::SmtpCredentials,
    ) -> Result<(), SubmissionError> {
        Err(SubmissionError::Unavailable)
    }

    fn challenge_limits(&self) -> Result<configuration::MailLimits, &'static str> {
        Err("mail_verification_budget_unavailable")
    }

    /// Bind an opaque original-recipient marker before a challenge is issued.
    /// A transport alone is not a qualified persistent verification budget.
    fn verification_mailbox(
        &self,
        _deployment: &[u8; 32],
        _recipient: &str,
        _control: &MailControl<'_>,
    ) -> Result<Zeroizing<[u8; 32]>, &'static str> {
        Err("mail_verification_budget_unavailable")
    }

    fn reserve_verification(
        &self,
        _mailbox: &[u8; 32],
        _control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        Err("mail_verification_budget_unavailable")
    }

    fn submit(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), SubmissionError>;
}

/// One provider selection. Replacing it changes no account/challenge semantics;
/// the default allocates no backend and makes no network or background work.
#[derive(Default)]
pub struct VerificationMailer {
    transport: Option<Arc<dyn MailTransport>>,
}

/// A challenge retains only its original adapter and opaque mailbox marker.
/// No caller may replace either at verification time or obtain a raw getter.
pub(super) struct VerificationBudget {
    transport: Arc<dyn MailTransport>,
    mailbox: Zeroizing<[u8; 32]>,
}
impl VerificationBudget {
    pub(super) fn reserve(&self, control: &MailControl<'_>) -> Result<(), &'static str> {
        self.transport.reserve_verification(&self.mailbox, control)
    }
}
impl VerificationMailer {
    pub(super) fn challenge_limits(&self) -> Result<configuration::MailLimits, &'static str> {
        self.transport
            .as_ref()
            .ok_or("mail_verification_budget_unavailable")?
            .challenge_limits()?
            .validate()
    }

    pub(super) fn verification_budget(
        &self,
        deployment: &[u8; 32],
        recipient: &str,
        control: &MailControl<'_>,
    ) -> Result<VerificationBudget, &'static str> {
        let transport = self
            .transport
            .as_ref()
            .ok_or("mail_verification_budget_unavailable")?;
        let mailbox = transport.verification_mailbox(deployment, recipient, control)?;
        Ok(VerificationBudget {
            transport: Arc::clone(transport),
            mailbox,
        })
    }
    pub(super) fn is_configured(&self) -> bool {
        self.transport.is_some()
    }
    pub fn with_transport(transport: impl MailTransport + 'static) -> Self {
        Self {
            transport: Some(Arc::new(transport)),
        }
    }

    pub fn send(&self, mail: VerificationMail, control: &MailControl<'_>) -> Result<(), MailError> {
        self.send_with_template(mail, control, None)
    }

    pub(super) fn send_with_template(
        &self,
        mail: VerificationMail,
        control: &MailControl<'_>,
        template: Option<&MailTemplate>,
    ) -> Result<(), MailError> {
        let effective = control.until(mail.expires);
        effective.check()?;
        let transport = self.transport.as_ref().ok_or(MailError::Unavailable)?;
        let (subject, body) = match (mail.purpose, template) {
            (MailPurpose::Registration, Some(template)) => {
                (template.subject.as_str(), template.body.as_str())
            }
            (purpose, _) => purpose.template(),
        };
        let (before, after) = body.split_once(MAIL_CODE).ok_or(MailError::NotSent)?;
        let mut text = Zeroizing::new(String::with_capacity(
            before.len() + mail.code.len() + after.len(),
        ));
        text.push_str(before);
        text.push_str(&mail.code);
        text.push_str(after);
        effective.check()?;
        let result = transport.submit(
            MailMessage {
                recipient: mail.recipient.as_str(),
                subject,
                text: &text,
            },
            &effective,
        );
        match result {
            Ok(()) => effective.check().map_err(|_| MailError::DeliveryUnknown),
            Err(SubmissionError::Unknown) => Err(MailError::DeliveryUnknown),
            Err(error) => {
                effective.check()?;
                Err(match error {
                    SubmissionError::Unavailable => MailError::Unavailable,
                    SubmissionError::NotSubmitted => MailError::NotSent,
                    SubmissionError::Unknown => unreachable!(),
                })
            }
        }
    }
}

pub(super) use ekdys_peer::account::email::valid_mailbox as valid_recipient;

#[cfg(test)]
mod tests;
