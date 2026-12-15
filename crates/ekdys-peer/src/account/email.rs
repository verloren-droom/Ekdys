//! One mailbox workflow over fresh authenticated requests. No automatic replay.
use super::{Candidate, registration::Status};
use crate::{Connector, Control};
use ekdys_core::{JsonObject, encoding::parse_hex};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

// Conservative ASCII addr-spec subset. Preserve local-part case; do not claim
// RFC-wide normalization, alias equivalence or proof of mailbox ownership.
pub fn valid_mailbox(value: &str) -> bool {
    if value.len() > 254 {
        return false;
    }
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local.len() <= 64
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_`{|}~".contains(&byte))
        && valid_mail_domain(domain)
}

pub(super) fn valid_mail_domain(domain: &str) -> bool {
    domain.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

/// Registration preserves local-part case and canonicalizes only the DNS domain.
pub fn same_mailbox(registered: &str, login: &str) -> bool {
    registered
        .split_once('@')
        .zip(login.split_once('@'))
        .is_some_and(|((local, domain), (other, host))| {
            local == other && domain.eq_ignore_ascii_case(host)
        })
}

pub const SCOPE: &str = "dev.ekdys.account-email";
pub const REGISTRATION_SCOPE: &str = "dev.ekdys.account-registration";
pub const REGISTRATION_PROOF_BYTES: usize = 32;
pub const LIFETIME: Duration = Duration::from_secs(300);
pub const MAX_REQUEST: usize = 1024;
pub const MAX_CODE_ATTEMPTS: u8 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    Register,
    RegistrationApplication,
    RegistrationStatus,
    Recover,
    ChangeEmail,
}

pub const RECOVERY_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

#[derive(Clone, Copy)]
pub enum CodeFormat {
    Decimal,
    Recovery,
}

pub struct CodeAnswer {
    pub code: Zeroizing<String>,
    pub password: Option<Zeroizing<String>>,
}

impl From<Zeroizing<String>> for CodeAnswer {
    fn from(code: Zeroizing<String>) -> Self {
        Self {
            code,
            password: None,
        }
    }
}

impl CodeFormat {
    pub const fn bytes(self) -> usize {
        match self {
            Self::Decimal => 8,
            Self::Recovery => 16,
        }
    }

    pub fn valid(self, code: &[u8]) -> bool {
        code.len() == self.bytes()
            && code.iter().all(|byte| match self {
                Self::Decimal => byte.is_ascii_digit(),
                Self::Recovery => RECOVERY_ALPHABET.contains(byte),
            })
    }

    pub const fn prompt(self) -> &'static str {
        match self {
            Self::Decimal => "Eight-digit mailbox code: ",
            Self::Recovery => "16-character mailbox recovery code: ",
        }
    }
}

impl Operation {
    pub const fn code_format(self) -> CodeFormat {
        match self {
            Self::Recover => CodeFormat::Recovery,
            _ => CodeFormat::Decimal,
        }
    }
}

/// Borrow secrets from a zeroizing envelope; never deserialize into plain Strings.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request<'a> {
    pub version: u8,
    pub operation: Operation,
    pub instance: &'a str,
    pub deployment: &'a str,
    pub email: &'a str,
    pub user: Option<&'a str>,
    pub password: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<super::registration::Platform>,
}
impl<'a> Request<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if bytes.len() > MAX_REQUEST {
            return Err("peer_account_protocol");
        }
        let JsonObject(value): JsonObject<Self> =
            serde_json::from_slice(bytes).map_err(|_| "peer_account_protocol")?;
        value.validate()?;
        Ok(value)
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        let identity = self
            .user
            .and_then(|s| s.strip_prefix("user:"))
            .and_then(parse_hex::<16>);
        let password = self.password.is_some_and(super::password::valid_password);
        if self.version != 1
            || [self.instance, self.deployment]
                .iter()
                .any(|s| parse_hex::<32>(s).is_none_or(|v| v == [0; 32]))
            || !(3..=254).contains(&self.email.len())
            || !self.email.is_ascii()
            || self.email.bytes().any(|b| b.is_ascii_control())
            || (self.platform.is_some()
                && !matches!(
                    self.operation,
                    Operation::Register | Operation::RegistrationApplication
                ))
            || match self.operation {
                Operation::ChangeEmail => identity.is_none_or(|v| v == [0; 16]) || !password,
                _ => self.user.is_some() || self.password.is_some(),
            }
        {
            return Err("peer_account_protocol");
        }
        Ok(())
    }
    pub fn bytes(&self) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        self.validate()?;
        super::json_frame(&[], self, MAX_REQUEST).map_err(|_| "peer_account_protocol")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Submission {
    Accepted,
    Unknown,
}

pub enum CodePrompt {
    Initial(Submission, u32),
    Retry,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CodeRejection {
    Retry,
    Ended,
    MailboxInUse,
}

impl CodeRejection {
    const fn tag(self) -> u8 {
        match self {
            Self::Retry => 7,
            Self::Ended => 8,
            Self::MailboxInUse => 10,
        }
    }

    pub fn reply(self, flow: &[u8; 16]) -> Zeroizing<Vec<u8>> {
        message(flow, self.tag(), &[])
    }
}

pub fn issued(
    flow: &[u8; 16],
    status: Submission,
    expires: Instant,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let remaining = expires
        .saturating_duration_since(Instant::now())
        .min(LIFETIME);
    let milliseconds = remaining.as_millis() as u32;
    if milliseconds == 0 {
        return Err("account_email_expired");
    }
    let tag = match status {
        Submission::Accepted => 1,
        Submission::Unknown => 2,
    };
    Ok(message(flow, tag, &milliseconds.to_be_bytes()))
}

pub fn registration_status(flow: &[u8; 16], status: Status) -> Zeroizing<Vec<u8>> {
    message(flow, status.wire(), &[])
}

const EMAIL_UNAVAILABLE: u8 = 9;
const MAIL_NOT_CONFIGURED: u8 = 11;

pub fn email_unavailable(flow: &[u8; 16]) -> Zeroizing<Vec<u8>> {
    message(flow, EMAIL_UNAVAILABLE, &[])
}
pub fn mail_not_configured(flow: &[u8; 16]) -> Zeroizing<Vec<u8>> {
    message(flow, MAIL_NOT_CONFIGURED, &[])
}
pub fn step<'a>(
    bytes: &'a [u8],
    flow: &[u8; 16],
    tag: u8,
    length: usize,
) -> Result<&'a [u8], &'static str> {
    if bytes.len() != 17 + length || bytes[0] != tag || &bytes[1..17] != flow {
        return Err("peer_account_protocol");
    }
    Ok(&bytes[17..])
}
fn message(flow: &[u8; 16], tag: u8, body: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(vec![tag]);
    bytes.extend_from_slice(flow);
    bytes.extend_from_slice(body);
    bytes
}

/// Consume once into an encrypted local channel or a private terminal.
pub enum Receipt {
    Registration(Status),
    VerificationEnded,
    EmailUnavailable,
    MailNotConfigured,
    MailboxInUse,
    Completed(Completed),
}

pub struct Completed(Zeroizing<Vec<u8>>);
impl Receipt {
    /// Check a completion against the candidate before accepting it over a local channel.
    pub fn parse(
        bytes: Zeroizing<Vec<u8>>,
        candidate: &Candidate,
        user: Option<&str>,
        includes_password: bool,
        expected_password: Option<&str>,
    ) -> Result<Self, &'static str> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Completion<'a> {
            id: &'a str,
            role: &'a str,
            record_hash: &'a str,
            revision: u64,
            password: Option<&'a str>,
        }
        let JsonObject(value): JsonObject<Completion<'_>> =
            serde_json::from_slice(&bytes).map_err(|_| "peer_account_protocol")?;
        if value
            .id
            .strip_prefix("user:")
            .and_then(parse_hex::<16>)
            .is_none_or(|v| v == [0; 16])
            || user.is_some_and(|user| user != value.id)
            || value.role != "user"
            || parse_hex::<32>(value.record_hash) != Some(candidate.hash)
            || value.revision != candidate.revision
            || match value.password {
                Some(password) => {
                    !includes_password
                        || !super::password::valid_password(password)
                        || expected_password.is_some_and(|expected| password != expected)
                }
                None => includes_password,
            }
        {
            return Err("peer_account_protocol");
        }
        Ok(Self::Completed(Completed(bytes)))
    }
    pub fn deliver(self, mut output: impl Write) -> Result<(), &'static str> {
        let bytes = match self {
            Self::Registration(state) => Zeroizing::new(
                serde_json::to_vec(&serde_json::json!({"state": state}))
                    .map_err(|_| "peer_account_protocol")?,
            ),
            Self::VerificationEnded => {
                Zeroizing::new(br#"{"state":"verification-ended"}"#.to_vec())
            }
            Self::EmailUnavailable => Zeroizing::new(br#"{"state":"email-unavailable"}"#.to_vec()),
            Self::MailNotConfigured => {
                Zeroizing::new(br#"{"state":"mail-not-configured"}"#.to_vec())
            }
            Self::MailboxInUse => Zeroizing::new(br#"{"state":"mailbox-in-use"}"#.to_vec()),
            Self::Completed(verified) => verified.0,
        };
        output
            .write_all(&bytes)
            .and_then(|()| output.flush())
            .map_err(|_| "peer_account_email_unknown")
    }
}

/// Any failure after confirmation might follow a committed credential change.
#[derive(Default)]
pub struct Confirmation(std::cell::Cell<bool>);
impl Confirmation {
    pub fn result<T>(&self, result: Result<T, &'static str>) -> Result<T, &'static str> {
        result.map_err(|error| {
            if self.0.get() {
                if error.contains("cleanup_failed") {
                    "peer_account_email_unknown_cleanup_failed"
                } else {
                    "peer_account_email_unknown"
                }
            } else {
                error
            }
        })
    }
}

pub fn execute(
    connector: &Connector,
    request: &Request<'_>,
    deadline: Instant,
    check: &dyn Fn() -> Result<(), &'static str>,
    code: impl FnMut(CodePrompt) -> Result<CodeAnswer, &'static str>,
    confirm: impl FnOnce(&Candidate) -> Result<[u8; 32], &'static str>,
    confirmation: &Confirmation,
) -> Result<Receipt, &'static str> {
    execute_with(
        request,
        deadline,
        check,
        code,
        confirm,
        confirmation,
        |body, control| connector.query(body, control),
    )
}

pub fn execute_with(
    request: &Request<'_>,
    deadline: Instant,
    check: &dyn Fn() -> Result<(), &'static str>,
    mut code: impl FnMut(CodePrompt) -> Result<CodeAnswer, &'static str>,
    confirm: impl FnOnce(&Candidate) -> Result<[u8; 32], &'static str>,
    confirmation: &Confirmation,
    exchange: impl Fn(&[u8], &Control<'_>) -> Result<Zeroizing<Vec<u8>>, &'static str>,
) -> Result<Receipt, &'static str> {
    let deadline = deadline.min(Instant::now() + LIFETIME);
    let cancelled = || check().is_err();
    let query = |bytes: &[u8]| {
        check()?;
        let network = Control::new(Instant::now(), &cancelled)
            .with_deadline(deadline)
            .with_limit(MAX_REQUEST);
        network.with_release(check, |guarded| exchange(bytes, guarded))
    };
    let response = query(&request.bytes()?)?;
    if response.len() < 17 || response[1..17] == [0; 16] {
        return Err("peer_account_protocol");
    }
    let status_only = matches!(
        request.operation,
        Operation::RegistrationApplication | Operation::RegistrationStatus
    );
    if let Some(status) = Status::from_wire(response[0]) {
        if response.len() == 17
            && (status_only
                || (request.operation == Operation::Register && status == Status::PendingApproval))
        {
            return Ok(Receipt::Registration(status));
        }
        return Err("peer_account_protocol");
    }
    if status_only {
        return if response.len() == 17 && response[0] == EMAIL_UNAVAILABLE {
            Ok(Receipt::EmailUnavailable)
        } else {
            Err("peer_account_protocol")
        };
    }
    if matches!(request.operation, Operation::Register | Operation::Recover) && response.len() == 17
    {
        match response[0] {
            EMAIL_UNAVAILABLE => return Ok(Receipt::EmailUnavailable),
            MAIL_NOT_CONFIGURED => return Ok(Receipt::MailNotConfigured),
            _ => {}
        }
    }
    let status = match response[0] {
        1 => Submission::Accepted,
        2 => Submission::Unknown,
        _ => return Err("peer_account_protocol"),
    };
    let flow = response[1..17].try_into().expect("checked flow");
    let lifetime = u32::from_be_bytes(
        response[17..]
            .try_into()
            .map_err(|_| "peer_account_protocol")?,
    );
    if lifetime == 0 || u128::from(lifetime) > LIFETIME.as_millis() {
        return Err("peer_account_protocol");
    }
    let effective = (Instant::now() + Duration::from_millis(u64::from(lifetime))).min(deadline);
    let remaining = effective
        .saturating_duration_since(Instant::now())
        .as_millis() as u32;
    if remaining == 0 {
        return Err("account_email_expired");
    }
    // Cancellation is an explicit precommit operation, never a replay or a
    // claim that an already dispatched confirmation was rolled back.
    let abort = || {
        let _ = query(&message(&flow, 0, &[]));
    };
    let mut attempts = 0;
    let mut prompt = CodePrompt::Initial(status, remaining);
    let (candidate, expected_password) = loop {
        check()?;
        let value = code(prompt)
            .and_then(|value| {
                if request.operation.code_format().valid(value.code.as_bytes())
                    && match (request.operation, value.password.as_deref()) {
                        (Operation::Register | Operation::Recover, Some(password)) => {
                            super::password::valid_user_password(password)
                        }
                        (Operation::Register, None) | (_, Some(_)) => false,
                        (_, None) => true,
                    }
                {
                    Ok(value)
                } else {
                    Err("peer_account_protocol")
                }
            })
            .inspect_err(|_| abort())?;
        attempts += 1;
        let mut answer = message(&flow, 2, &[]);
        answer.reserve_exact(value.code.len() + value.password.as_ref().map_or(0, |p| p.len()));
        answer.extend_from_slice(value.code.as_bytes());
        if let Some(password) = &value.password {
            answer.extend_from_slice(password.as_bytes());
        }
        let response = query(&answer)?;
        drop(answer);
        if request.operation == Operation::Register
            && step(&response, &flow, CodeRejection::MailboxInUse.tag(), 0).is_ok()
        {
            return Ok(Receipt::MailboxInUse);
        }
        if matches!(request.operation, Operation::Register | Operation::Recover) {
            if step(&response, &flow, CodeRejection::Ended.tag(), 0).is_ok() {
                return Ok(Receipt::VerificationEnded);
            }
            if step(&response, &flow, CodeRejection::Retry.tag(), 0).is_ok() {
                if attempts >= MAX_CODE_ATTEMPTS {
                    abort();
                    return Err("peer_account_protocol");
                }
                prompt = CodePrompt::Retry;
                continue;
            }
        }
        let candidate = Candidate::parse(&response).inspect_err(|_| abort())?;
        let expected_password = if request.operation == Operation::Recover {
            value
                .password
                .as_deref()
                .map(|password| super::password::user_password(password))
                .transpose()
                .inspect_err(|_| abort())?
        } else {
            None
        };
        break (candidate, expected_password);
    };
    let hash = confirm(&candidate)
        .and_then(|hash| {
            if hash == candidate.hash {
                Ok(hash)
            } else {
                Err("peer_account_email_confirmation")
            }
        })
        .inspect_err(|_| abort())?;
    check()?;
    confirmation.0.set(true);
    Receipt::parse(
        query(&message(&flow, 3, &hash))?,
        &candidate,
        request.user,
        request.operation != Operation::Register,
        expected_password.as_deref().map(String::as_str),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_receipt_matches_the_selected_password() {
        let candidate = Candidate {
            hash: [7; 32],
            revision: 2,
        };
        let user = format!("user:{}", "12".repeat(16));
        let chosen = super::super::password::user_password("一个有效的自定义密码Pa$$1234").unwrap();
        let receipt = |password: &str| {
            Zeroizing::new(
                serde_json::to_vec(&serde_json::json!({
                    "id": user, "role": "user", "recordHash": "07".repeat(32),
                    "revision": candidate.revision, "password": password,
                }))
                .unwrap(),
            )
        };
        assert!(
            Receipt::parse(
                receipt(&chosen),
                &candidate,
                Some(&user),
                true,
                Some(&chosen)
            )
            .is_ok()
        );
        assert!(
            Receipt::parse(
                receipt(&"00".repeat(32)),
                &candidate,
                Some(&user),
                true,
                Some(&chosen)
            )
            .is_err()
        );
    }

    #[test]
    fn protocol_refuses_extra_authority_positional_requests_and_cross_phase_messages() {
        let valid = serde_json::json!({"version":1,"operation":"register","instance":"1".repeat(64),"deployment":"2".repeat(64),"email":"test@example.test","user":null,"password":null});
        assert!(Request::parse(&serde_json::to_vec(&valid).unwrap()).is_ok());
        for field in ["role", "grant", "source"] {
            let mut value = valid.clone();
            value[field] = serde_json::json!("administrator");
            assert!(Request::parse(&serde_json::to_vec(&value).unwrap()).is_err());
        }
        let mut value = valid.clone();
        value["version"] = serde_json::json!(2);
        assert!(Request::parse(&serde_json::to_vec(&value).unwrap()).is_err());
        let mut value = valid.clone();
        value["user"] = serde_json::json!(format!("user:{}", "3".repeat(32)));
        assert!(Request::parse(&serde_json::to_vec(&value).unwrap()).is_err());
        let positional = serde_json::json!([
            1,
            "register",
            "1".repeat(64),
            "2".repeat(64),
            "test@example.test",
            null,
            null
        ]);
        assert!(Request::parse(&serde_json::to_vec(&positional).unwrap()).is_err());
        let mut duplicate = serde_json::to_vec(&valid).unwrap();
        duplicate.pop();
        duplicate.extend_from_slice(b",\"operation\":\"recover\"}");
        assert!(Request::parse(&duplicate).is_err());
        let flow = [3; 16];
        let code = message(&flow, 2, b"12345678");
        assert!(step(&code, &[4; 16], 2, 8).is_err());
        assert!(step(&code, &flow, 3, 8).is_err());
        assert!(step(&code, &flow, 2, 7).is_err());
    }
}
