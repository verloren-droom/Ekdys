//! Release credentials after TLS verifies the selected server and its challenge binds
//! the independent account selection to this connection. The chosen transport
//! controls whether the client must also present a certificate.
//! This protocol owns no credential cache, directory, permission or current.
use super::session::{AccountSession, authenticated};
use crate::Conversation;
use ekdys_core::encoding::parse_hex;
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

pub const SCOPE: &str = "dev.ekdys.account-password";
const PROBE: &[u8] = b"Ekdys account service probe\0\x01";
/// Validate the wire text in place; no decoded secret copy is needed.
pub fn valid_password(password: &str) -> bool {
    password.len() == 64
        && password
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Canonical wire credential for a password typed by an ordinary user.
/// Generated 64-hex credentials already use the canonical representation.
pub const MIN_USER_PASSWORD_CHARACTERS: usize = 8;
pub const MAX_USER_PASSWORD_BYTES: usize = 64;

pub fn valid_user_password(password: &str) -> bool {
    password.len() <= MAX_USER_PASSWORD_BYTES
        && password.chars().count() >= MIN_USER_PASSWORD_CHARACTERS
        && !password.chars().any(|character| {
            character.is_whitespace()
                || character.is_control()
                || matches!(character as u32,
                    0x00ad | 0x034f | 0x061c | 0x115f..=0x1160 | 0x17b4..=0x17b5
                    | 0x180b..=0x180f | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x206f
                    | 0x2800 | 0x3164 | 0xd800..=0xf8ff | 0xfe00..=0xfe0f | 0xfeff
                    | 0xffa0 | 0xfff0..=0xffff | 0x13430..=0x13455 | 0x1bca0..=0x1bca3
                    | 0x1d173..=0x1d17a | 0xe0000..=0xe0fff | 0xf0000..=0x10ffff
                )
                || (character as u32 & 0xfffe) == 0xfffe
        })
}

pub fn user_password(password: &str) -> Result<Zeroizing<String>, &'static str> {
    if valid_password(password) {
        return Ok(Zeroizing::new(password.to_owned()));
    }
    if !valid_user_password(password) {
        return Err("peer_account_password_invalid");
    }
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    digest.update(b"Ekdys ordinary password input\0\x01");
    digest.update(password.as_bytes());
    Ok(Zeroizing::new(ekdys_core::encoding::encode_hex(
        digest.finish().as_ref(),
    )))
}

#[cfg(test)]
mod user_password_tests {
    use super::*;

    #[test]
    fn canonical_credentials_require_visible_bounded_input() {
        for rejected in [
            "few",
            "long-password\u{200b}!",
            "long-password\u{202e}!",
            "long-password\u{3164}!",
            "long-password\u{fe0f}!",
            "long-password\u{0007}!",
            "long password--!",
        ] {
            assert!(user_password(rejected).is_err());
        }
        assert!(user_password("Abcd123").is_err());
        assert!(user_password("Abcd123!").is_ok());
        assert!(user_password(&"密".repeat(22)).is_err());
        assert!(user_password(&format!("{}a", "密".repeat(21))).is_ok());
        let chosen = user_password("一个有效的自定义密码Pa$$1234").unwrap();
        assert!(valid_password(&chosen));
        assert_eq!(user_password(&chosen).unwrap().as_str(), chosen.as_str());
        assert_ne!(
            user_password("一个有效的自定义密码Pa$$1235")
                .unwrap()
                .as_str(),
            chosen.as_str()
        );
    }
}
const DOMAIN: &[u8] = b"Ekdys remote account password\0\x01";
const IDENTITY: &[u8] = b"Ekdys remote password identity\0\x01";
const BYTES: usize = 80;

pub enum Credential {
    Password(Zeroizing<String>),
    Remember(Zeroizing<String>, Zeroizing<[u8; 32]>),
    Resume(Zeroizing<[u8; 32]>),
    Revoke(Zeroizing<[u8; 32]>),
}

impl Credential {
    pub fn parse(bytes: &[u8], resumable: bool) -> Result<Self, &'static str> {
        let invalid = "account_unauthorized";
        let password = |raw| {
            let value = std::str::from_utf8(raw).map_err(|_| invalid)?;
            if !valid_password(value) {
                return Err(invalid);
            }
            Ok(Zeroizing::new(value.to_owned()))
        };
        let token = |raw: &[u8]| {
            let key: [u8; 32] = raw.try_into().map_err(|_| invalid)?;
            if key == [0; 32] {
                return Err(invalid);
            }
            Ok(Zeroizing::new(key))
        };
        match bytes.len() {
            64 => Ok(Self::Password(password(bytes)?)),
            96 if resumable => Ok(Self::Remember(
                password(&bytes[..64])?,
                token(&bytes[64..])?,
            )),
            32 if resumable => Ok(Self::Resume(token(bytes)?)),
            33 if resumable && bytes[0] == 1 => Ok(Self::Revoke(token(&bytes[1..])?)),
            _ => Err(invalid),
        }
    }

    pub fn password(&self) -> Option<&str> {
        match self {
            Self::Password(value) | Self::Remember(value, _) => Some(value.as_str()),
            Self::Resume(_) | Self::Revoke(_) => None,
        }
    }

    pub fn from_public(
        password: Option<Zeroizing<String>>,
        remember: Option<Zeroizing<String>>,
        resume: Option<Zeroizing<String>>,
        revoke: bool,
    ) -> Result<Self, &'static str> {
        let token = |raw: Zeroizing<String>| {
            parse_hex::<32>(&raw)
                .filter(|key| *key != [0; 32])
                .map(Zeroizing::new)
                .ok_or("server_request_invalid")
        };
        match (password, remember, resume, revoke) {
            (Some(password), None, None, false) => Ok(Self::Password(password)),
            (Some(password), Some(key), None, false) => Ok(Self::Remember(password, token(key)?)),
            (None, None, Some(key), false) => Ok(Self::Resume(token(key)?)),
            (None, None, Some(key), true) => Ok(Self::Revoke(token(key)?)),
            _ => Err("server_request_invalid"),
        }
    }

    fn bytes(&self) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let password = self.password();
        if password.is_some_and(|value| !valid_password(value)) {
            return Err("peer_account_password_invalid");
        }
        let suffix = match self {
            Self::Password(_) => 0,
            Self::Remember(_, key) | Self::Resume(key) => key.len(),
            Self::Revoke(key) => 1 + key.len(),
        };
        let mut frame = Zeroizing::new(Vec::with_capacity(password.map_or(0, str::len) + suffix));
        if let Some(password) = password {
            frame.extend_from_slice(password.as_bytes());
        }
        match self {
            Self::Remember(_, key) | Self::Resume(key) => frame.extend_from_slice(&**key),
            Self::Revoke(key) => {
                frame.push(1);
                frame.extend_from_slice(&**key);
            }
            Self::Password(_) => {}
        }
        Ok(frame)
    }
}

pub fn probe(
    conversation: &mut Conversation<'_, '_>,
    instance: &[u8; 32],
    deployment: &[u8; 32],
) -> Result<(), &'static str> {
    let mut payload = PROBE.to_vec();
    payload.extend_from_slice(instance);
    payload.extend_from_slice(deployment);
    conversation.send(&payload)?;
    if conversation.receive()?.as_slice() != payload {
        return Err("peer_account_protocol");
    }
    Ok(())
}

pub fn accept_probe(
    payload: &[u8],
    instance: &[u8; 32],
    deployment: &[u8; 32],
) -> Result<bool, &'static str> {
    let Some(selection) = payload.strip_prefix(PROBE) else {
        return Ok(false);
    };
    if selection.len() != 64 || selection[..32] != *instance || selection[32..] != *deployment {
        return Err("account_unauthorized");
    }
    Ok(true)
}

#[derive(Clone, PartialEq, Eq)]
pub struct UserSelection {
    pub instance: [u8; 32],
    pub deployment: [u8; 32],
    pub user: [u8; 16],
}
impl UserSelection {
    pub fn new(instance: &str, deployment: &str, user: &str) -> Result<Self, &'static str> {
        let invalid = "peer_account_selection_invalid";
        Ok(Self {
            instance: parse_hex(instance)
                .filter(|v| *v != [0; 32])
                .ok_or(invalid)?,
            deployment: parse_hex(deployment)
                .filter(|v| *v != [0; 32])
                .ok_or(invalid)?,
            user: user
                .strip_prefix("user:")
                .and_then(parse_hex)
                .filter(|v| *v != [0; 16])
                .ok_or(invalid)?,
        })
    }
    pub fn to_bytes(&self) -> Result<Vec<u8>, &'static str> {
        if self.instance == [0; 32] || self.deployment == [0; 32] || self.user == [0; 16] {
            return Err("peer_account_selection_invalid");
        }
        let mut bytes = Vec::with_capacity(BYTES);
        bytes.extend_from_slice(&self.instance);
        bytes.extend_from_slice(&self.deployment);
        bytes.extend_from_slice(&self.user);
        Ok(bytes)
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() != BYTES {
            return Err("peer_account_protocol");
        }
        let selection = Self {
            instance: bytes[..32].try_into().expect("checked selection"),
            deployment: bytes[32..64].try_into().expect("checked selection"),
            user: bytes[64..].try_into().expect("checked selection"),
        };
        selection.to_bytes().map_err(|_| "peer_account_protocol")?;
        Ok(selection)
    }
}
pub fn challenge(selection: &UserSelection, binding: &[u8; 32]) -> Result<Vec<u8>, &'static str> {
    let mut bytes = DOMAIN.to_vec();
    bytes.extend_from_slice(&selection.to_bytes()?);
    let mut nonce = [0; 32];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| "peer_account_unavailable")?;
    bytes.extend_from_slice(&nonce);
    bytes.extend_from_slice(binding);
    Ok(bytes)
}
pub fn check_challenge(
    bytes: &[u8],
    selected: &UserSelection,
    binding: &[u8; 32],
) -> Result<(), &'static str> {
    let offset = DOMAIN.len();
    if bytes.len() != offset + BYTES + 64
        || !bytes.starts_with(DOMAIN)
        || bytes[offset..offset + BYTES] != selected.to_bytes()?
        || bytes[offset + BYTES + 32..] != *binding
    {
        return Err("peer_account_protocol");
    }
    Ok(())
}
pub fn identity(selection: &UserSelection) -> Result<Vec<u8>, &'static str> {
    identity_for(selection, 1)
}
pub(super) fn identity_for(selection: &UserSelection, role: u8) -> Result<Vec<u8>, &'static str> {
    let mut bytes = IDENTITY.to_vec();
    bytes.extend_from_slice(&selection.to_bytes()?);
    bytes.push(role);
    Ok(bytes)
}
pub fn login<T>(
    conversation: &mut Conversation<'_, '_>,
    selected: &UserSelection,
    password: Zeroizing<String>,
    operation: impl FnOnce(&mut AccountSession<'_, '_, '_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let expected = authenticate(conversation, selected, password)?;
    authenticated(conversation, expected, operation)
}
/// The mailbox is a login name. Only the server returns the stable subject,
/// after checking the credential. A fresh selector binds the challenge even
/// when the mailbox is unknown.
pub struct MailboxLogin<'a> {
    pub mailbox: &'a str,
    pub selection: UserSelection,
}

pub enum LoginName<'a> {
    Subject(UserSelection),
    Mailbox(MailboxLogin<'a>),
}

impl<'a> LoginName<'a> {
    pub fn parse(instance: &str, deployment: &str, name: &'a str) -> Result<Self, &'static str> {
        if name.contains('@') {
            MailboxLogin::new(instance, deployment, name).map(Self::Mailbox)
        } else {
            UserSelection::new(instance, deployment, name).map(Self::Subject)
        }
    }

    pub fn selection(&self) -> &UserSelection {
        match self {
            Self::Subject(selected) => selected,
            Self::Mailbox(login) => &login.selection,
        }
    }
}

const MAILBOX: &[u8] = b"Ekdys mailbox login\0\x01";
impl<'a> MailboxLogin<'a> {
    pub fn new(instance: &str, deployment: &str, mailbox: &'a str) -> Result<Self, &'static str> {
        if !super::email::valid_mailbox(mailbox) {
            return Err("peer_account_selection_invalid");
        }
        let mut user = [0; 16];
        SystemRandom::new()
            .fill(&mut user)
            .map_err(|_| "peer_account_unavailable")?;
        let selection = UserSelection {
            instance: parse_hex(instance).ok_or("peer_account_selection_invalid")?,
            deployment: parse_hex(deployment).ok_or("peer_account_selection_invalid")?,
            user,
        };
        selection.to_bytes()?;
        Ok(Self { mailbox, selection })
    }

    pub fn parse(frame: &'a [u8]) -> Result<Option<Self>, &'static str> {
        let Some(body) = frame.strip_prefix(MAILBOX) else {
            return Ok(None);
        };
        let (raw, text) = body
            .split_at_checked(BYTES)
            .ok_or("peer_account_protocol")?;
        let mailbox = std::str::from_utf8(text).map_err(|_| "peer_account_protocol")?;
        if !super::email::valid_mailbox(mailbox) {
            return Err("peer_account_protocol");
        }
        Ok(Some(Self {
            selection: UserSelection::parse(raw)?,
            mailbox,
        }))
    }

    pub(super) fn authenticate(
        &self,
        conversation: &mut Conversation<'_, '_>,
        credential: &Credential,
        role: u8,
    ) -> Result<UserSelection, &'static str> {
        if credential.password().is_none() {
            return Err("account_unauthorized");
        }
        let mut start = Zeroizing::new(MAILBOX.to_vec());
        start.extend_from_slice(&self.selection.to_bytes()?);
        start.extend_from_slice(self.mailbox.as_bytes());
        conversation.send(&start)?;
        check_challenge(
            &conversation.receive()?,
            &self.selection,
            &conversation.account_binding()?,
        )?;
        conversation.check_release()?;
        conversation.send(&credential.bytes()?)?;
        let reply = conversation.receive()?;
        let raw = reply
            .strip_prefix(IDENTITY)
            .and_then(|v| v.strip_suffix(&[role]))
            .ok_or("peer_account_protocol")?;
        let selected = UserSelection::parse(raw)?;
        if selected.instance != self.selection.instance
            || selected.deployment != self.selection.deployment
        {
            return Err("peer_account_protocol");
        }
        conversation.check_release()?;
        Ok(selected)
    }

    pub fn login<T>(
        &self,
        conversation: &mut Conversation<'_, '_>,
        credential: Credential,
        operation: impl FnOnce(
            &mut AccountSession<'_, '_, '_>,
            &UserSelection,
        ) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let selected = self.authenticate(conversation, &credential, 1)?;
        drop(credential);
        authenticated(conversation, identity(&selected)?, |session| {
            operation(session, &selected)
        })
    }
}

pub fn login_public<T>(
    conversation: &mut Conversation<'_, '_>,
    selected: &UserSelection,
    credential: Credential,
    operation: impl FnOnce(&mut AccountSession<'_, '_, '_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let expected = identity(selected)?;
    authenticate_credential(conversation, selected, &credential.bytes()?, &expected)?;
    drop(credential);
    authenticated(conversation, expected, operation)
}
pub(super) fn authenticate(
    conversation: &mut Conversation<'_, '_>,
    selected: &UserSelection,
    password: Zeroizing<String>,
) -> Result<Vec<u8>, &'static str> {
    let expected = identity(selected)?;
    authenticate_for(conversation, selected, &password, &expected)?;
    Ok(expected)
}
pub(super) fn authenticate_for(
    conversation: &mut Conversation<'_, '_>,
    selected: &UserSelection,
    password: &str,
    expected: &[u8],
) -> Result<(), &'static str> {
    if !valid_password(password) {
        return Err("peer_account_password_invalid");
    }
    authenticate_credential(conversation, selected, password.as_bytes(), expected)
}

pub(super) fn authenticate_public(
    conversation: &mut Conversation<'_, '_>,
    selected: &UserSelection,
    credential: &Credential,
    expected: &[u8],
) -> Result<(), &'static str> {
    authenticate_credential(conversation, selected, &credential.bytes()?, expected)
}

fn authenticate_credential(
    conversation: &mut Conversation<'_, '_>,
    selected: &UserSelection,
    credential: &[u8],
    expected: &[u8],
) -> Result<(), &'static str> {
    conversation.send(&selected.to_bytes()?)?;
    let challenge = conversation.receive()?;
    check_challenge(&challenge, selected, &conversation.account_binding()?)?;
    conversation.check_release()?;
    conversation.send(credential)?;
    if conversation.receive()?.as_slice() != expected {
        return Err("peer_account_protocol");
    }
    Ok(())
}
