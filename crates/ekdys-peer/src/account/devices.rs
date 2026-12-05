//! One password-authenticated self-service change, with explicit confirmation.
use super::{DeviceChallenge, DeviceSelection, SELECTION_BYTES, device, password};
use crate::Conversation;
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;
pub const SCOPE: &str = "dev.ekdys.account-devices";
const DOMAIN: &[u8] = b"Ekdys remote device enrollment\0\x01";

pub enum Request {
    Register([u8; 32]),
    Revoke(u64),
}
impl Request {
    pub fn bytes(&self) -> Result<Vec<u8>, &'static str> {
        match self {
            Self::Register(key) if *key != [0; 32] => {
                let mut bytes = vec![3];
                bytes.extend_from_slice(key);
                Ok(bytes)
            }
            Self::Revoke(generation) if *generation != 0 => {
                let mut bytes = vec![4];
                bytes.extend_from_slice(&generation.to_be_bytes());
                Ok(bytes)
            }
            _ => Err("peer_account_device_request_invalid"),
        }
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        let request = match bytes {
            [3, key @ ..] if key.len() == 32 => {
                Self::Register(key.try_into().expect("checked key"))
            }
            [4, generation @ ..] if generation.len() == 8 => Self::Revoke(u64::from_be_bytes(
                generation.try_into().expect("checked generation"),
            )),
            _ => return Err("peer_account_device_request_invalid"),
        };
        request.bytes()?;
        Ok(request)
    }
    pub fn operation(&self) -> u8 {
        match self {
            Self::Register(_) => 3,
            Self::Revoke(_) => 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub operation: u8,
    pub hash: [u8; 32],
    pub revision: u64,
    pub generation: u64,
}
impl Candidate {
    pub fn bytes(&self) -> Result<Vec<u8>, &'static str> {
        if !matches!(self.operation, 3 | 4)
            || self.hash == [0; 32]
            || self.revision == 0
            || self.generation == 0
        {
            return Err("peer_account_device_candidate_invalid");
        }
        let mut bytes = vec![self.operation];
        bytes.extend_from_slice(&self.hash);
        bytes.extend_from_slice(&self.revision.to_be_bytes());
        bytes.extend_from_slice(&self.generation.to_be_bytes());
        Ok(bytes)
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() != 49 {
            return Err("peer_account_device_candidate_invalid");
        }
        let candidate = Self {
            operation: bytes[0],
            hash: bytes[1..33].try_into().expect("checked hash"),
            revision: u64::from_be_bytes(bytes[33..41].try_into().expect("checked revision")),
            generation: u64::from_be_bytes(bytes[41..49].try_into().expect("checked generation")),
        };
        candidate.bytes()?;
        Ok(candidate)
    }
}

pub fn enrollment_message(
    selected: &DeviceSelection,
    local: &[u8],
    binding: &[u8; 32],
) -> Result<Vec<u8>, &'static str> {
    if !DeviceChallenge::matches(local, selected, 1) {
        return Err("peer_account_protocol");
    }
    let mut bytes = DOMAIN.to_vec();
    bytes.extend_from_slice(&selected.to_bytes()?);
    bytes.extend_from_slice(local);
    bytes.extend_from_slice(binding);
    Ok(bytes)
}
pub fn check_enrollment(
    bytes: &[u8],
    user: &password::UserSelection,
    key: &[u8; 32],
    binding: &[u8; 32],
) -> Result<DeviceSelection, &'static str> {
    let offset = DOMAIN.len() + SELECTION_BYTES;
    if bytes.len() != offset + device::BYTES + 32 || !bytes.starts_with(DOMAIN) {
        return Err("peer_account_protocol");
    }
    let selected = DeviceSelection::parse(&bytes[DOMAIN.len()..offset])?;
    if selected.instance != user.instance
        || selected.deployment != user.deployment
        || selected.user != user.user
        || selected.key != *key
        || bytes != enrollment_message(&selected, &bytes[offset..offset + device::BYTES], binding)?
    {
        return Err("peer_account_protocol");
    }
    Ok(selected)
}

/// Tracks only delivery uncertainty. It never authorizes or retries a change.
#[derive(Default)]
pub struct Confirmation(AtomicBool);
impl Confirmation {
    pub fn result<T>(&self, result: Result<T, &'static str>) -> Result<T, &'static str> {
        result.map_err(|error| {
            if self.0.load(Ordering::Relaxed) {
                if error.contains("cleanup_failed") {
                    "peer_account_device_change_unknown_cleanup_failed"
                } else {
                    "peer_account_device_change_unknown"
                }
            } else {
                error
            }
        })
    }
}
pub struct Change<'a> {
    pub selected: &'a password::UserSelection,
    pub password: Zeroizing<String>,
    pub request: Request,
}
pub fn manage(
    conversation: &mut Conversation<'_, '_>,
    change: Change<'_>,
    sign: impl FnOnce(&[u8]) -> Result<[u8; 64], &'static str>,
    confirm: impl FnOnce(&Candidate) -> Result<[u8; 32], &'static str>,
    confirmation: &Confirmation,
) -> Result<Candidate, &'static str> {
    let request = change.request.bytes()?;
    password::authenticate(conversation, change.selected, change.password)?;
    conversation.send(&request)?;
    let generation = match change.request {
        Request::Register(key) => {
            let message = conversation.receive()?;
            let selected = check_enrollment(
                &message,
                change.selected,
                &key,
                &conversation.account_binding()?,
            )?;
            conversation.check_release()?;
            let signature = sign(&message)?;
            conversation.send(&signature)?;
            selected.generation
        }
        Request::Revoke(generation) => generation,
    };
    let candidate = Candidate::parse(&conversation.receive()?)?;
    if candidate.operation != change.request.operation() || candidate.generation != generation {
        return Err("peer_account_protocol");
    }
    let selected = confirm(&candidate)?;
    if selected != candidate.hash {
        return Err("peer_account_device_confirmation");
    }
    conversation.check_release()?;
    confirmation.0.store(true, Ordering::Relaxed);
    conversation.send(&selected)?;
    if Candidate::parse(&conversation.receive()?)? != candidate {
        return Err("peer_account_protocol");
    }
    Ok(candidate)
}
