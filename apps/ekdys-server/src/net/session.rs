//! Short-lived sessions bound to explicit bootstrap identities and revocation.

use crate::bootstrap::credentials::BootstrapCredentials;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub(super) const SESSION_TTL: Duration = Duration::from_secs(900);
pub(super) const COOKIE: &str = "__Host-ekdys_session";

pub(super) struct Sessions {
    pub(super) credentials: BootstrapCredentials,
    pub(super) slots: Box<[Slot]>,
}

/// Trusted management of the current short-lived sessions, without network ownership.
pub struct SessionControl {
    sessions: Arc<Mutex<Sessions>>,
}

impl SessionControl {
    pub(super) fn new(sessions: Arc<Mutex<Sessions>>) -> Self {
        Self { sessions }
    }

    /// Invalidate the current token and signal its connection; the lease owns cleanup.
    pub fn revoke(&self, subject_id: &str) -> Result<(), &'static str> {
        let mut sessions = self.sessions.lock().map_err(|_| "session_lock_failed")?;
        let index = sessions
            .credentials
            .index_for_id(subject_id)
            .ok_or("invalid_subject")?;
        sessions.revoke(index);
        Ok(())
    }

    /// Refuse future logins with this bootstrap credential in the current process.
    /// The same lock invalidates its current session and signals its connection.
    pub fn revoke_credential(&self, subject_id: &str) -> Result<(), &'static str> {
        let mut sessions = self.sessions.lock().map_err(|_| "session_lock_failed")?;
        let index = sessions
            .credentials
            .index_for_id(subject_id)
            .ok_or("invalid_subject")?;
        sessions.credentials.revoke(index);
        sessions.revoke(index);
        Ok(())
    }

    /// Apply a fully verified policy without replacing stable slots or sessions.
    /// File reads and signature verification belong to the caller, outside this lock.
    pub fn apply_credentials(&self, candidate: BootstrapCredentials) -> Result<(), &'static str> {
        let mut sessions = self.sessions.lock().map_err(|_| "session_lock_failed")?;
        let revoked = sessions.credentials.apply_restrictions(candidate)?;
        for (index, revoke) in revoked.iter().enumerate() {
            if *revoke {
                sessions.revoke(index);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Slot {
    pub(super) session: Option<Session>,
    pub(super) active: Option<(u64, Arc<AtomicBool>)>,
}
pub(super) struct Session {
    token: Zeroizing<String>,
    pub(super) expires: Instant,
}

/// Issued after Cookie authentication, for one connection in this process.
pub(super) struct ConnectionBinding {
    index: usize,
    pub(super) connection: u64,
    pub(super) expires: Instant,
}

impl ConnectionBinding {
    // The actor's local slot number refers to its independently configured subject.
    pub(super) fn subject(&self) -> u8 {
        u8::try_from(self.index + 1).expect("verified bootstrap slot")
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum BindError {
    Unauthorized,
    Active,
    Closing,
}

impl Sessions {
    pub(super) fn new(credentials: BootstrapCredentials) -> Self {
        let slots = (0..credentials.subject_count())
            .map(|_| Slot::default())
            .collect();
        Self { credentials, slots }
    }

    pub(super) fn bind_connection(
        &mut self,
        token: &str,
        connection: u64,
        close: &Arc<AtomicBool>,
        now: Instant,
    ) -> Result<ConnectionBinding, BindError> {
        let index = self
            .subject_index(token, now)
            .ok_or(BindError::Unauthorized)?;
        let slot = &mut self.slots[index];
        if let Some((_, current)) = &slot.active {
            return Err(if current.load(Ordering::Acquire) {
                BindError::Closing
            } else {
                BindError::Active
            });
        }
        let expires = slot
            .session
            .as_ref()
            .ok_or(BindError::Unauthorized)?
            .expires;
        slot.active = Some((connection, Arc::clone(close)));
        Ok(ConnectionBinding {
            index,
            connection,
            expires,
        })
    }

    pub(super) fn is_current(&self, binding: &ConnectionBinding, now: Instant) -> bool {
        let slot = &self.slots[binding.index];
        now < binding.expires
            && slot
                .session
                .as_ref()
                .is_some_and(|session| now < session.expires)
            && slot.active.as_ref().is_some_and(|(id, closed)| {
                *id == binding.connection && !closed.load(Ordering::Acquire)
            })
    }

    pub(super) fn release_connection(&mut self, binding: &ConnectionBinding) {
        let slot = &mut self.slots[binding.index];
        if slot
            .active
            .as_ref()
            .is_some_and(|(id, _)| *id == binding.connection)
        {
            slot.active = None;
        }
    }

    pub(super) fn subject_index(&self, token: &str, now: Instant) -> Option<usize> {
        self.slots.iter().position(|slot| {
            slot.session.as_ref().is_some_and(|s| {
                bool::from(s.token.as_bytes().ct_eq(token.as_bytes())) && now < s.expires
            })
        })
    }
    pub(super) fn login(
        &mut self,
        credential: &str,
        now: Instant,
    ) -> Result<Zeroizing<String>, &'static str> {
        let subject_index = self
            .credentials
            .subject_index(credential)
            .ok_or("unauthorized")?;
        let mut random = Zeroizing::new([0u8; 32]);
        rustls::crypto::ring::default_provider()
            .secure_random
            .fill(random.as_mut())
            .map_err(|_| "random_failed")?;
        let digits = b"0123456789abcdef";
        let mut token = Zeroizing::new(String::with_capacity(random.len() * 2));
        for byte in random.iter() {
            token.push(char::from(digits[usize::from(byte >> 4)]));
            token.push(char::from(digits[usize::from(byte & 15)]));
        }
        if let Some((_, close)) = &self.slots[subject_index].active {
            close.store(true, Ordering::Release);
        }
        self.slots[subject_index].session = Some(Session {
            token: token.clone(),
            expires: now + SESSION_TTL,
        });
        Ok(token)
    }
    pub(super) fn logout(&mut self, token: &str, now: Instant) -> bool {
        let Some(subject_index) = self.subject_index(token, now) else {
            return false;
        };
        self.revoke(subject_index);
        true
    }

    fn revoke(&mut self, subject_index: usize) {
        let slot = &mut self.slots[subject_index];
        if let Some((_, close)) = &slot.active {
            close.store(true, Ordering::Release);
        }
        slot.session = None;
    }
}
