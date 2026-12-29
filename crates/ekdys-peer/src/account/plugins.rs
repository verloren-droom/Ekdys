//! Logical plugin sessions belong to one authenticated account conversation.
use super::session::{CommandHeader, CommandSequence};
use zeroize::Zeroizing;

pub const OPEN: u8 = 5;
pub const CHECK: u8 = 6;
pub const CLOSE: u8 = 7;
pub const FOREGROUND: u8 = 8;
pub const CALL: u8 = 10;
pub const ATTACHMENT: u8 = 17;
pub const PROFILE: u8 = 12;
pub const MAX_CALL_BYTES: usize = ekdys_core::MAX_PLUGIN_INPUT_BYTES;
pub const MAX_ATTACHMENT_FRAME_BYTES: usize = 14 * 1024;
pub const MAX_REPLY_BYTES: usize = 3072;

pub const MAX_ACCOUNT_PROJECTION_REFS: usize = 20;
pub const DELETED_ACCOUNT_IDS: &str = "deletedAccountIds";

const PACKAGE_DIGEST_BYTES: usize = 32;
const SESSION_ID_BYTES: usize = 32;
pub const OPEN_BYTES: usize = PACKAGE_DIGEST_BYTES + 1;
const SESSION_BYTES: usize = PACKAGE_DIGEST_BYTES + SESSION_ID_BYTES;

pub type PackageDigest = [u8; PACKAGE_DIGEST_BYTES];
pub type SessionId = [u8; SESSION_ID_BYTES];

pub fn reply_limit(attachment: bool, read: bool) -> usize {
    if attachment && read {
        ekdys_core::MAX_ATTACHMENT_INPUT_BYTES
    } else {
        MAX_REPLY_BYTES
    }
}

pub enum OpenReply<T> {
    Denied,
    Opened(T),
    PackageNotSelected,
    ServiceUnavailable,
}

impl<T> OpenReply<T> {
    pub fn lease(self) -> Option<T> {
        match self {
            Self::Opened(id) => Some(id),
            Self::Denied | Self::PackageNotSelected | Self::ServiceUnavailable => None,
        }
    }
}

pub const OPEN_DENIED: u8 = 0;
pub const OPENED: u8 = 1;
pub const OPEN_PACKAGE_NOT_SELECTED: u8 = 2;
pub const OPEN_SERVICE_UNAVAILABLE: u8 = 3;

pub fn flag(byte: u8) -> Result<bool, &'static str> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err("account_plugin_protocol"),
    }
}

pub fn open_payload(package: &PackageDigest, background: bool) -> [u8; OPEN_BYTES] {
    let mut request = [0; OPEN_BYTES];
    let (digest, rest) = request.split_at_mut(PACKAGE_DIGEST_BYTES);
    digest.copy_from_slice(package);
    rest[0] = u8::from(background);
    request
}

pub fn parse_open(body: &[u8]) -> Result<(&PackageDigest, bool), &'static str> {
    let Some((package, [background])) = body.split_first_chunk::<PACKAGE_DIGEST_BYTES>() else {
        return Err("account_plugin_protocol");
    };
    Ok((package, flag(*background)?))
}

pub(crate) fn session_payload(package: &PackageDigest, id: &SessionId) -> [u8; SESSION_BYTES] {
    let mut request = [0; SESSION_BYTES];
    let (digest, session) = request.split_at_mut(PACKAGE_DIGEST_BYTES);
    digest.copy_from_slice(package);
    session.copy_from_slice(id);
    request
}

pub fn parse_session(body: &[u8]) -> Result<(&PackageDigest, &SessionId), &'static str> {
    let (package, rest) = body
        .split_first_chunk::<PACKAGE_DIGEST_BYTES>()
        .ok_or("account_plugin_protocol")?;
    let id = rest.try_into().map_err(|_| "account_plugin_protocol")?;
    Ok((package, id))
}

pub(super) fn call_payload(
    sequence: &mut CommandSequence,
    attachment: bool,
    package: &PackageDigest,
    id: &SessionId,
    value: &str,
) -> Result<(CommandHeader, Zeroizing<Vec<u8>>), &'static str> {
    validate_call(value, attachment)?;
    let header = sequence.issue(if attachment { ATTACHMENT } else { CALL }, true)?;
    let prefix = header.bytes();
    let mut body = Zeroizing::new(Vec::with_capacity(
        prefix.len() + SESSION_BYTES + value.len(),
    ));
    body.extend_from_slice(prefix);
    body.extend_from_slice(package);
    body.extend_from_slice(id);
    body.extend_from_slice(value.as_bytes());
    Ok((header, body))
}

pub fn parse_account_call(
    body: &[u8],
    attachment: bool,
) -> Result<(&PackageDigest, &SessionId, &str), &'static str> {
    let invalid = "account_plugin_call_invalid";
    let (session, payload) = body.split_at_checked(SESSION_BYTES).ok_or(invalid)?;
    let (package, id) = parse_session(session).map_err(|_| invalid)?;
    let value = std::str::from_utf8(payload).map_err(|_| invalid)?;
    validate_call(value, attachment)?;
    Ok((package, id, value))
}

pub fn validate_call(value: &str, attachment: bool) -> Result<(), &'static str> {
    let limit = if attachment {
        ekdys_core::MAX_ATTACHMENT_INPUT_BYTES
    } else {
        MAX_CALL_BYTES
    };
    if value.len() > limit
        || value.trim().is_empty()
        || value
            .chars()
            .any(|character| character.is_control() || matches!(character, '\u{2028}' | '\u{2029}'))
    {
        return Err("account_plugin_call_invalid");
    }
    Ok(())
}

/// Results belong to the soliciting connection. A lost response can follow a commit.
pub enum CallReply {
    Denied,
    Read(Zeroizing<String>),
    Committed(Zeroizing<String>),
    Rejected,
    Unknown,
}

impl CallReply {
    pub(crate) fn encode(&self, header: CommandHeader) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let (status, payload) = match self {
            Self::Denied => (0, ""),
            Self::Read(value) => (1, value.as_str()),
            Self::Committed(value) => (2, value.as_str()),
            Self::Rejected => (3, ""),
            Self::Unknown => (4, ""),
        };
        let prefix = header.bytes();
        if payload.len() > reply_limit(header.attachment(), status == 1) {
            return Err("account_plugin_reply_invalid");
        }
        let mut frame = Zeroizing::new(Vec::with_capacity(prefix.len() + 1 + payload.len()));
        frame.extend_from_slice(prefix);
        frame.push(status);
        frame.extend_from_slice(payload.as_bytes());
        Ok(frame)
    }

    pub(crate) fn parse(frame: &[u8], header: CommandHeader) -> Result<Self, &'static str> {
        let invalid = "account_plugin_reply_invalid";
        let Some((&status, payload)) = frame
            .strip_prefix(header.bytes())
            .and_then(|body| body.split_first())
        else {
            return Err(invalid);
        };
        if payload.len() > reply_limit(header.attachment(), status == 1) {
            return Err(invalid);
        }
        match (status, payload) {
            (0, []) => Ok(Self::Denied),
            (3, []) => Ok(Self::Rejected),
            (4, []) => Ok(Self::Unknown),
            (1 | 2, bytes) => {
                let value =
                    Zeroizing::new(std::str::from_utf8(bytes).map_err(|_| invalid)?.to_owned());
                Ok(if status == 1 {
                    Self::Read(value)
                } else {
                    Self::Committed(value)
                })
            }
            _ => Err(invalid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_attachment_reads_carry_full_pages() {
        let prefix = CommandHeader::new(1, ATTACHMENT);
        let page = Zeroizing::new("a".repeat(ekdys_core::MAX_ATTACHMENT_INPUT_BYTES));
        let read = CallReply::Read(page.clone());
        let mut frame = read.encode(prefix).unwrap();
        assert!(
            matches!(CallReply::parse(&frame, prefix), Ok(CallReply::Read(data)) if data == page)
        );
        let regular = CommandHeader::new(1, CALL);
        assert!(read.encode(regular).is_err());
        let mut oversized = frame.clone();
        oversized[..regular.bytes().len()].copy_from_slice(regular.bytes());
        assert!(CallReply::parse(&oversized, regular).is_err());
        assert!(CallReply::Committed(page).encode(prefix).is_err());
        frame[prefix.bytes().len()] = 2;
        assert!(CallReply::parse(&frame, prefix).is_err());
        frame[prefix.bytes().len()] = 1;
        frame.push(b'a');
        assert!(CallReply::parse(&frame, prefix).is_err());
    }

    #[test]
    fn call_frames_preserve_byte_limits_and_results() {
        let value = "é".repeat(MAX_CALL_BYTES / 2);
        let package = [1; PACKAGE_DIGEST_BYTES];
        let id = [2; SESSION_ID_BYTES];
        assert_eq!(
            parse_open(&open_payload(&package, true)),
            Ok((&package, true))
        );
        assert_eq!(
            parse_session(&session_payload(&package, &id)),
            Ok((&package, &id))
        );
        let mut calls = CommandSequence::default();
        assert!(call_payload(&mut calls, false, &package, &id, &format!("{value}a")).is_err());
        let (prefix, frame) = call_payload(&mut calls, false, &package, &id, &value).unwrap();
        let (accepted, call) = CommandSequence::default().accept(&frame, true).unwrap();
        assert_eq!(prefix, accepted);
        assert_eq!(
            parse_account_call(call, false),
            Ok((&package, &id, value.as_str()))
        );
        assert!(parse_session(call).is_err());
        assert!(parse_account_call(&call[..SESSION_BYTES - 1], false).is_err());
        assert!(validate_call(&format!("{value}a"), false).is_err());
        for value in ["", "  ", "a\nb", "a\u{2028}b"] {
            assert!(validate_call(value, false).is_err());
        }
        let text = "é".repeat(MAX_REPLY_BYTES / 2);
        let frame = CallReply::Committed(Zeroizing::new(text.clone()))
            .encode(prefix)
            .unwrap();
        assert!(matches!(
            CallReply::parse(&frame, prefix),
            Ok(CallReply::Committed(value)) if *value == text
        ));
        assert!(CallReply::parse(&frame, CommandHeader::new(2, CALL)).is_err());
        assert!(CallReply::parse(&frame, CommandHeader::new(1, ATTACHMENT)).is_err());
        for malformed in [&[0, b'a'][..], &[1, 0xff], &[5]] {
            assert!(
                CallReply::parse(&[prefix.bytes().as_slice(), malformed].concat(), prefix).is_err()
            );
        }
        assert!(
            CallReply::Read(Zeroizing::new(format!("{text}a")))
                .encode(prefix)
                .is_err()
        );
    }
}
