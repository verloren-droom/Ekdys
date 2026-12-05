//! Bounded, process-local email challenges above the trusted mail adapter.
//!
//! Keep one owner per deployment lifecycle. No persistence, account activation,
//! login, Host grant or public network endpoint is created here. Restart drops
//! every challenge; a future admitted client route must also limit its sources.
//! Registration, ordinary recovery and mailbox changes share quotas with distinct purposes.
use super::mail::{
    MailControl, MailError, MailPurpose, Recipient, VerificationBudget, VerificationMail,
    VerificationMailer,
};
use crate::encoding::parse_hex;
use ekdys_peer::account::{
    email::{CodeFormat, RECOVERY_ALPHABET},
    registration::MailTemplate,
};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

#[cfg(test)]
const LIFETIME: Duration = Duration::from_secs(300);
const RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_RECORDS: usize = 64;
const MAX_SENDS: usize = 8;
const MAX_CHECKS: usize = 64;
const MAILBOX_DOMAIN: &[u8] = b"Ekdys verification mailbox\0\x01";
const CODE_DOMAIN: &[u8] = b"Ekdys registration code\0\x01";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationError {
    Deployment,
    Random,
    Limited,
    Rejected,
    Mail(MailError),
    Budget(&'static str),
}

pub(super) enum CodeAttempt<T> {
    Verified(T),
    Rejected(ekdys_peer::account::email::CodeRejection),
}
impl From<MailError> for VerificationError {
    fn from(error: MailError) -> Self {
        Self::Mail(error)
    }
}
impl VerificationError {
    /// Trusted local consumers retain infrastructure diagnostics without exposing
    /// mailbox/code mismatch details or changing their existing rejection code.
    pub fn account_error(self, rejected: &'static str) -> &'static str {
        match self {
            Self::Budget(code) => code,
            _ => rejected,
        }
    }
}

/// Public correlation only. Possession grants neither email proof nor login.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ChallengeId([u8; 16]);

/// Provider acceptance is separate from verification. An unknown submission
/// retains this same ID/code/expiry; it is never automatically resent.
pub struct IssuedChallenge {
    pub id: ChallengeId,
    pub expires: Instant,
    pub submission: Result<(), MailError>,
}

struct Entry {
    id: ChallengeId,
    mailbox: Zeroizing<[u8; 32]>,
    verifier: Zeroizing<[u8; 32]>,
    expires: Instant,
    cooldown: Instant,
    attempts: u8,
    purpose: Purpose,
    budget: Option<VerificationBudget>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Registration,
    Recovery([u8; 32]),
    EmailChange([u8; 32]),
}
impl Purpose {
    fn code_format(self) -> CodeFormat {
        match self {
            Self::Recovery(_) => CodeFormat::Recovery,
            _ => CodeFormat::Decimal,
        }
    }
}
impl Entry {
    fn retire(&mut self) {
        self.attempts = 0;
        self.verifier.zeroize();
        self.budget = None;
    }
}

/// This owner alone mutates challenge state and quotas through `&mut self`.
/// Only keyed verification material is retained, never raw codes or addresses.
/// No Clone/Debug/Serialize, timers, worker threads, retries or second database.
pub struct EmailChallenges {
    deployment: [u8; 32],
    key: Zeroizing<[u8; 32]>,
    entries: Vec<Entry>,
    sends: VecDeque<Instant>,
    checks: VecDeque<Instant>,
}
impl EmailChallenges {
    pub(super) fn require_deployment(&self, deployment: &[u8; 32]) -> Result<(), &'static str> {
        if &self.deployment != deployment {
            return Err("account_deployment_mismatch");
        }
        Ok(())
    }
    pub fn new(deployment: &str) -> Result<Self, VerificationError> {
        let deployment = parse_hex(deployment).ok_or(VerificationError::Deployment)?;
        let mut key = Zeroizing::new([0; 32]);
        SystemRandom::new()
            .fill(&mut *key)
            .map_err(|_| VerificationError::Random)?;
        Ok(Self {
            deployment,
            key,
            entries: Vec::new(),
            sends: VecDeque::new(),
            checks: VecDeque::new(),
        })
    }

    fn mac(&self, domain: &[u8], parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
        let key = hmac::Key::new(hmac::HMAC_SHA256, &*self.key);
        let mut context = hmac::Context::with_key(&key);
        context.update(domain);
        context.update(&self.deployment);
        for part in parts {
            context.update(part);
        }
        Zeroizing::new(
            context
                .sign()
                .as_ref()
                .try_into()
                .expect("HMAC-SHA256 is 32 bytes"),
        )
    }

    fn prune(&mut self, now: Instant) {
        self.entries.retain_mut(|entry| {
            if now >= entry.expires {
                entry.retire();
            }
            now < entry.expires || now < entry.cooldown
        });
        for times in [&mut self.sends, &mut self.checks] {
            while times
                .front()
                .is_some_and(|time| now.duration_since(*time) >= RATE_WINDOW)
            {
                times.pop_front();
            }
        }
    }

    /// At most one submission per mailbox in the original five-minute lifetime,
    /// including consumed, exhausted, failed and unknown deliveries. Reserve the
    /// challenge and rate slot BEFORE calling the adapter, even if it unwinds.
    pub fn issue(
        &mut self,
        recipient: Zeroizing<String>,
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
    ) -> Result<IssuedChallenge, VerificationError> {
        self.issue_registration(recipient, mailer, control, None)
    }

    pub(super) fn issue_registration(
        &mut self,
        recipient: Zeroizing<String>,
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
        template: Option<&MailTemplate>,
    ) -> Result<IssuedChallenge, VerificationError> {
        self.issue_for(recipient, Purpose::Registration, mailer, control, template)
    }

    pub(super) fn issue_recovery(
        &mut self,
        recipient: Zeroizing<String>,
        binding: [u8; 32],
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
    ) -> Result<IssuedChallenge, VerificationError> {
        self.issue_for(recipient, Purpose::Recovery(binding), mailer, control, None)
    }

    pub(super) fn issue_email_change(
        &mut self,
        recipient: Zeroizing<String>,
        binding: [u8; 32],
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
    ) -> Result<IssuedChallenge, VerificationError> {
        self.issue_for(
            recipient,
            Purpose::EmailChange(binding),
            mailer,
            control,
            None,
        )
    }

    fn verifier(
        &self,
        purpose: Purpose,
        id: ChallengeId,
        mailbox: &[u8],
        code: &str,
    ) -> Zeroizing<[u8; 32]> {
        match purpose {
            Purpose::Registration => self.mac(CODE_DOMAIN, &[&id.0, mailbox, code.as_bytes()]),
            Purpose::Recovery(binding) => self.mac(
                b"Ekdys ordinary account recovery code\0\x01",
                &[&binding, &id.0, mailbox, code.as_bytes()],
            ),
            Purpose::EmailChange(binding) => self.mac(
                b"Ekdys ordinary account email change code\0\x01",
                &[&binding, &id.0, mailbox, code.as_bytes()],
            ),
        }
    }

    fn issue_for(
        &mut self,
        recipient: Zeroizing<String>,
        purpose: Purpose,
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
        template: Option<&MailTemplate>,
    ) -> Result<IssuedChallenge, VerificationError> {
        control.check()?;
        if !mailer.is_configured() {
            return Err(MailError::Unavailable.into());
        }
        let limits = mailer
            .challenge_limits()
            .map_err(VerificationError::Budget)?;
        let mut recipient = Recipient::new(recipient)?;
        recipient.canonicalize_domain();
        let now = Instant::now();
        self.prune(now);
        let mailbox = self.mac(MAILBOX_DOMAIN, &[recipient.as_str().as_bytes()]);
        if self.entries.len() >= MAX_RECORDS
            || self.sends.len() >= MAX_SENDS
            || self
                .entries
                .iter()
                .any(|entry| now < entry.cooldown && bool::from(entry.mailbox.ct_eq(&*mailbox)))
        {
            return Err(VerificationError::Limited);
        }
        let expires = now
            .checked_add(Duration::from_secs(u64::from(
                limits.challenge_lifetime_seconds,
            )))
            .ok_or(VerificationError::Random)?;
        let cooldown = now
            .checked_add(Duration::from_secs(u64::from(
                limits.mailbox_cooldown_seconds,
            )))
            .ok_or(VerificationError::Random)?;
        let mut id = [0; 16];
        SystemRandom::new()
            .fill(&mut id)
            .map_err(|_| VerificationError::Random)?;
        let id = ChallengeId(id);
        if self.entries.iter().any(|entry| entry.id == id) {
            return Err(VerificationError::Random);
        }
        let code = match purpose.code_format() {
            CodeFormat::Decimal => random_code()?,
            CodeFormat::Recovery => random_recovery_code()?,
        };
        let verifier = self.verifier(purpose, id, &*mailbox, &code);
        let budget = mailer
            .verification_budget(&self.deployment, recipient.as_str(), control)
            .map_err(VerificationError::Budget)?;
        control.check()?;
        self.entries.push(Entry {
            id,
            mailbox,
            verifier,
            expires,
            cooldown,
            attempts: limits.challenge_attempts,
            purpose,
            budget: Some(budget),
        });
        self.sends.push_back(now);
        let submission = mailer.send_with_template(
            VerificationMail::from_challenge(
                recipient,
                code,
                expires,
                match purpose {
                    Purpose::Registration => MailPurpose::Registration,
                    Purpose::Recovery(_) => MailPurpose::Recovery,
                    Purpose::EmailChange(_) => MailPurpose::EmailChange,
                },
            ),
            control,
            template,
        );
        if submission.is_err() && submission != Err(MailError::DeliveryUnknown) {
            self.entries
                .last_mut()
                .expect("reserved challenge")
                .retire();
        }
        Ok(IssuedChallenge {
            id,
            expires,
            submission,
        })
    }

    /// Every known challenge attempt spends a guess, even for a malformed code
    /// or wrong mailbox. Success consumes it before the final control check;
    /// output failure/cancellation cannot make that code usable a second time.
    pub fn verify(
        &mut self,
        id: ChallengeId,
        recipient: Zeroizing<String>,
        code: Zeroizing<String>,
        control: &MailControl<'_>,
    ) -> Result<VerifiedRegistration, VerificationError> {
        let (recipient, expires) =
            self.verify_for(id, recipient, code, Purpose::Registration, control)?;
        Ok(VerifiedRegistration {
            deployment: self.deployment,
            recipient,
            expires,
        })
    }

    pub(super) fn verify_registration_attempt(
        &mut self,
        id: ChallengeId,
        recipient: Zeroizing<String>,
        code: Zeroizing<String>,
        control: &MailControl<'_>,
    ) -> Result<CodeAttempt<VerifiedRegistration>, VerificationError> {
        use ekdys_peer::account::email::CodeRejection;
        match self.verify(id, recipient, code, control) {
            Ok(verified) => Ok(CodeAttempt::Verified(verified)),
            Err(VerificationError::Rejected)
                if self.entries.iter().any(|entry| {
                    entry.id == id && entry.attempts > 0 && Instant::now() < entry.expires
                }) =>
            {
                Ok(CodeAttempt::Rejected(CodeRejection::Retry))
            }
            Err(
                VerificationError::Rejected
                | VerificationError::Limited
                | VerificationError::Budget("mail_verification_limited"),
            ) => Ok(CodeAttempt::Rejected(CodeRejection::Ended)),
            Err(error) => Err(error),
        }
    }

    pub(super) fn verify_recovery(
        &mut self,
        id: ChallengeId,
        recipient: Zeroizing<String>,
        code: Zeroizing<String>,
        binding: [u8; 32],
        control: &MailControl<'_>,
    ) -> Result<VerifiedRecovery, VerificationError> {
        let (_, expires) =
            self.verify_for(id, recipient, code, Purpose::Recovery(binding), control)?;
        Ok(VerifiedRecovery {
            deployment: self.deployment,
            binding,
            expires,
        })
    }

    pub(super) fn verify_email_change(
        &mut self,
        id: ChallengeId,
        recipient: Zeroizing<String>,
        code: Zeroizing<String>,
        binding: [u8; 32],
        control: &MailControl<'_>,
    ) -> Result<Instant, VerificationError> {
        let (_, expires) =
            self.verify_for(id, recipient, code, Purpose::EmailChange(binding), control)?;
        Ok(expires)
    }

    fn verify_for(
        &mut self,
        id: ChallengeId,
        recipient: Zeroizing<String>,
        code: Zeroizing<String>,
        purpose: Purpose,
        control: &MailControl<'_>,
    ) -> Result<(Recipient, Instant), VerificationError> {
        control.check()?;
        let now = Instant::now();
        self.prune(now);
        if self.checks.len() >= MAX_CHECKS {
            return Err(VerificationError::Limited);
        }
        self.checks.push_back(now);
        let index = self
            .entries
            .iter()
            .position(|entry| entry.id == id)
            .ok_or(VerificationError::Rejected)?;
        if self.entries[index].attempts == 0 || now >= self.entries[index].expires {
            return Err(VerificationError::Rejected);
        }
        self.entries[index].attempts -= 1;
        let result = (|| {
            self.entries[index]
                .budget
                .as_ref()
                .expect("active challenge budget")
                .reserve(control)
                .map_err(VerificationError::Budget)?;
            if self.entries[index].purpose != purpose {
                return Err(VerificationError::Rejected);
            }
            let mut recipient = Recipient::new(recipient)?;
            recipient.canonicalize_domain();
            if !purpose.code_format().valid(code.as_bytes()) {
                return Err(VerificationError::Rejected);
            }
            let mailbox = self.mac(MAILBOX_DOMAIN, &[recipient.as_str().as_bytes()]);
            let verifier = self.verifier(purpose, id, &*mailbox, &code);
            if !bool::from(self.entries[index].verifier.ct_eq(&*verifier)) {
                return Err(VerificationError::Rejected);
            }
            Ok(recipient)
        })();
        if result.is_ok()
            || self.entries[index].attempts == 0
            || matches!(result, Err(VerificationError::Budget(_)))
        {
            self.entries[index].retire();
        }
        control.check()?;
        if Instant::now() >= self.entries[index].expires {
            return Err(VerificationError::Rejected);
        }
        let recipient = result.map_err(|error| match error {
            VerificationError::Budget(_) => error,
            _ => VerificationError::Rejected,
        })?;
        Ok((recipient, self.entries[index].expires))
    }
}

/// Private, move-only recovery proof. Only the original directory consumer can
/// use it, with the same deployment, directory, account and credential instance.
pub(super) struct VerifiedRecovery {
    deployment: [u8; 32],
    binding: [u8; 32],
    expires: Instant,
}
impl VerifiedRecovery {
    pub(super) fn until(mut self, deadline: Instant) -> Self {
        self.expires = self.expires.min(deadline);
        self
    }
    pub(super) fn require_current(
        &self,
        deployment: &[u8; 32],
        binding: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.require_delivery(control)?;
        if deployment != &self.deployment || !bool::from(self.binding.ct_eq(binding)) {
            return Err("user_recovery_rejected");
        }
        Ok(())
    }

    pub(super) fn require_delivery(&self, control: &MailControl<'_>) -> Result<(), &'static str> {
        control.check().map_err(|_| "user_recovery_rejected")?;
        if Instant::now() >= self.expires {
            return Err("user_recovery_rejected");
        }
        Ok(())
    }
}

/// One move-only, expiring email-control result for the trusted account consumer.
/// No public constructor or token serializer. It cannot grant an account, role,
/// session or Host capability; activation must apply its own final checks.
pub struct VerifiedRegistration {
    deployment: [u8; 32],
    recipient: Recipient,
    expires: Instant,
}
impl VerifiedRegistration {
    // Keep this proof through the activation candidate fsync and final checks.
    // Only the trusted account consumer can borrow or consume the address.
    pub(super) fn recipient(
        &self,
        deployment: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<&str, VerificationError> {
        control.check()?;
        if &self.deployment != deployment || Instant::now() >= self.expires {
            return Err(VerificationError::Rejected);
        }
        Ok(self.recipient.as_str())
    }

    pub(super) fn into_recipient_for(
        self,
        deployment: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<Zeroizing<String>, VerificationError> {
        self.recipient(deployment, control)?;
        Ok(self.recipient.into_secret())
    }
}

fn random_recovery_code() -> Result<Zeroizing<String>, VerificationError> {
    let mut bytes = Zeroizing::new([0; CodeFormat::Recovery.bytes()]);
    SystemRandom::new()
        .fill(&mut *bytes)
        .map_err(|_| VerificationError::Random)?;
    for byte in bytes.iter_mut() {
        // A 32-symbol alphabet divides the random byte's 256 outcomes evenly.
        *byte = RECOVERY_ALPHABET[usize::from(*byte & 31)];
    }
    Ok(Zeroizing::new(
        String::from_utf8(bytes.to_vec()).expect("ASCII recovery code"),
    ))
}

fn random_code() -> Result<Zeroizing<String>, VerificationError> {
    let mut bytes = Zeroizing::new([0; 4]);
    // Rejection sampling avoids modulo bias; even RNG rejection work is bounded.
    for _ in 0..16 {
        SystemRandom::new()
            .fill(&mut *bytes)
            .map_err(|_| VerificationError::Random)?;
        let mut value = Zeroizing::new(u32::from_be_bytes(*bytes));
        if *value >= 4_200_000_000 {
            continue;
        }
        *value %= 100_000_000;
        let mut digits = Zeroizing::new([b'0'; 8]);
        for digit in digits.iter_mut().rev() {
            *digit += (*value % 10) as u8;
            *value /= 10;
        }
        return Ok(Zeroizing::new(
            String::from_utf8(digits.to_vec()).expect("ASCII digits"),
        ));
    }
    Err(VerificationError::Random)
}

#[cfg(test)]
mod tests;
