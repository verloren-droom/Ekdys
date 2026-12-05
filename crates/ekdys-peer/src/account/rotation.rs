//! One explicit self-password rotation; no credential cache or retry owner.
use super::{
    Candidate,
    password::{self, UserSelection},
};
use crate::Conversation;
use ekdys_core::encoding::encode_hex;
use std::{
    io::Write,
    sync::atomic::{AtomicBool, Ordering},
};
use zeroize::Zeroizing;

pub const REPLACE: u8 = 13;
pub const SCOPE: &str = "dev.ekdys.account-rotation";
/// Tracks possible submission, never authorization or successful commitment.
#[derive(Default)]
pub struct Confirmation(AtomicBool);
impl Confirmation {
    pub fn result<T>(&self, result: Result<T, &'static str>) -> Result<T, &'static str> {
        result.map_err(|error| {
            if self.0.load(Ordering::Relaxed) {
                if error.contains("cleanup_failed") {
                    "peer_account_password_rotation_unknown_cleanup_failed"
                } else {
                    "peer_account_password_rotation_unknown"
                }
            } else {
                error
            }
        })
    }
}

/// A one-use secret receipt. Only trusted encrypted delivery consumes it.
pub struct Receipt {
    candidate: Candidate,
    user: [u8; 16],
    password: Zeroizing<Vec<u8>>,
}
impl Receipt {
    pub fn deliver(self, mut output: impl Write) -> Result<(), &'static str> {
        let mut encoded = Zeroizing::new(Vec::with_capacity(320));
        let password = std::str::from_utf8(&self.password).expect("validated password");
        writeln!(&mut *encoded,
            "{{\"state\":\"committed\",\"id\":\"user:{}\",\"role\":\"user\",\"recordHash\":\"{}\",\"revision\":{},\"revokesAllDevices\":true,\"password\":\"{}\"}}",
            encode_hex(&self.user), encode_hex(&self.candidate.hash), self.candidate.revision, password
        ).map_err(|_| "peer_account_password_rotation_unknown")?;
        output
            .write_all(&encoded)
            .and_then(|()| output.flush())
            .map_err(|_| "peer_account_password_rotation_unknown")
    }
}
pub fn rotate(
    conversation: &mut Conversation<'_, '_>,
    selected: &UserSelection,
    password: Zeroizing<String>,
    confirm: impl FnOnce(&Candidate) -> Result<[u8; 32], &'static str>,
    confirmation: &Confirmation,
) -> Result<Receipt, &'static str> {
    password::authenticate(conversation, selected, password)?;
    conversation.send(&[6])?;
    finish(conversation, selected.user, confirm, confirmation, false)?
        .ok_or("peer_account_protocol")
}

pub(super) fn finish(
    conversation: &mut Conversation<'_, '_>,
    user: [u8; 16],
    confirm: impl FnOnce(&Candidate) -> Result<[u8; 32], &'static str>,
    confirmation: &Confirmation,
    allow_rejection: bool,
) -> Result<Option<Receipt>, &'static str> {
    let response = conversation.receive()?;
    if allow_rejection && response.as_slice() == [0] {
        return Ok(None);
    }
    let candidate = Candidate::parse(&response)?;
    let hash = confirm(&candidate)?;
    if hash != candidate.hash {
        return Err("peer_account_rotation_confirmation");
    }
    conversation.check_release()?;
    confirmation.0.store(true, Ordering::Relaxed);
    conversation.send(&hash)?;
    let mut received = conversation.receive()?;
    if received.len() != 104
        || Candidate::parse(&received[..40])? != candidate
        || !received[40..]
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    {
        return Err("peer_account_protocol");
    }
    received.drain(..40);
    Ok(Some(Receipt {
        candidate,
        user,
        password: received,
    }))
}
