//! Process-local ordinary sessions. The directory remains the only authority.
use super::super::resume::Ticket;
use super::*;
use std::{cell::Cell, time::Duration};

pub(super) struct LoginTicket {
    user: [u8; 16],
    salt: Zeroizing<[u8; 32]>,
    ticket: Ticket,
}

pub(super) struct PendingPasswordLogin {
    instance: Arc<()>,
    expires: Instant,
    user: Option<[u8; 16]>,
    material: Zeroizing<[u8; 64]>,
}

pub(super) struct VerifiedPasswordLogin {
    expires: Instant,
    session: Option<UserSession>,
}

impl PendingPasswordLogin {
    pub(super) fn verify(self, password: &str) -> VerifiedPasswordLogin {
        let verified =
            super::super::password::verify(&self.material[..32], &self.material[32..], password);
        let session = self.user.filter(|_| verified).map(|user| {
            let salt = Zeroizing::new(self.material[..32].try_into().expect("fixed password salt"));
            UserSession::new(
                self.instance,
                user,
                self.expires,
                Authentication::Password(salt),
            )
        });
        VerifiedPasswordLogin {
            expires: self.expires,
            session,
        }
    }
}

/// Fixed ordinary identity for trusted consumers, never a permission proof.
pub struct UserIdentity {
    id: String,
}
impl UserIdentity {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn role(&self) -> &'static str {
        "user"
    }
}

/// Nonserializable, move-only session. No root, password, role setter or bearer.
/// The Arc only binds this object to a retained directory and bounds live slots.
pub struct UserSession {
    instance: Option<Arc<()>>,
    user: [u8; 16],
    identity: UserIdentity,
    authentication: Authentication,
    approved_client: Option<Device>,
    pub(super) expires: Instant,
}
// The random KDF salt identifies this exact password material. It is retained
// privately, never accepted as a bearer, and changes on every password rotation.
pub(super) enum Authentication {
    Password(Zeroizing<[u8; 32]>),
    Device(Device),
}
impl UserSession {
    pub fn expires(&self) -> Instant {
        self.expires
    }
    pub(super) fn validate(&self, active: &Active) -> Result<(), &'static str> {
        if Instant::now() >= self.expires {
            return Err("account_session_expired");
        }
        if self
            .instance
            .as_ref()
            .is_none_or(|i| !Arc::ptr_eq(i, &active.instance))
            || !active.users.iter().any(|u| {
                u.id == self.user
                    && u.enabled
                    && self
                        .approved_client
                        .is_none_or(|client| u.devices.contains(&client))
                    && match &self.authentication {
                        Authentication::Password(salt) => u.material[..32] == salt[..],
                        Authentication::Device(device) => u.devices.contains(device),
                    }
            })
        {
            return Err("account_session_revoked");
        }
        Ok(())
    }
    pub(super) fn new(
        instance: Arc<()>,
        user: [u8; 16],
        expires: Instant,
        authentication: Authentication,
    ) -> Self {
        Self {
            instance: Some(instance),
            user,
            identity: UserIdentity {
                id: encode_user_id(&user),
            },
            expires,
            authentication,
            approved_client: None,
        }
    }
    pub(super) fn bind_approved_client(&mut self, device: Device) {
        debug_assert!(device.kind == DeviceKind::ApprovedCertificate);
        self.approved_client = Some(device);
    }
    pub(super) fn password_user(&self, active: &Active) -> Result<[u8; 16], &'static str> {
        self.validate(active)?;
        if matches!(self.authentication, Authentication::Device(_)) {
            return Err("user_device_password_required");
        }
        Ok(self.user)
    }
    pub(super) fn close(&mut self) {
        self.instance.take();
    }
    pub fn logout(mut self) {
        self.close();
    }
}
impl UserDirectory {
    pub(super) fn remember_login(
        &mut self,
        session: &UserSession,
        key: &[u8; 32],
    ) -> Result<(), &'static str> {
        let active = self.0.as_mut().ok_or("user_directory_retired")?;
        session.validate(active)?;
        let Authentication::Password(salt) = &session.authentication else {
            return Err("account_unauthorized");
        };
        let now = Instant::now();
        active.login_tickets.retain(|entry| {
            entry.ticket.expires > now && !(entry.user == session.user && entry.ticket.matches(key))
        });
        if active
            .login_tickets
            .iter()
            .filter(|e| e.user == session.user)
            .count()
            >= 8
            && let Some(index) = active
                .login_tickets
                .iter()
                .position(|e| e.user == session.user)
        {
            active.login_tickets.remove(index);
        }
        if active.login_tickets.len() == 64 {
            active.login_tickets.remove(0);
        }
        active.login_tickets.push(LoginTicket {
            user: session.user,
            salt: salt.clone(),
            ticket: Ticket::new(key, session.expires),
        });
        Ok(())
    }

    pub(super) fn resume_login(
        &self,
        user: [u8; 16],
        key: &[u8; 32],
    ) -> Result<UserSession, &'static str> {
        let active = self.active()?;
        let entry = active
            .login_tickets
            .iter()
            .find(|entry| entry.user == user && entry.ticket.matches(key))
            .ok_or("account_unauthorized")?;
        let session = UserSession::new(
            active.instance.clone(),
            user,
            entry.ticket.expires,
            Authentication::Password(entry.salt.clone()),
        );
        session
            .validate(active)
            .map_err(|_| "account_unauthorized")?;
        Ok(session)
    }

    pub(super) fn revoke_device_login(&mut self, user: [u8; 16], key: &[u8; 32]) {
        if let Some(active) = self.0.as_mut() {
            active
                .login_tickets
                .retain(|entry| entry.user != user || !entry.ticket.matches(key));
        }
    }
    pub(super) fn revoke_login(&mut self, user: [u8; 16]) {
        if let Some(active) = self.0.as_mut() {
            active.login_tickets.retain(|entry| entry.user != user);
        }
    }

    /// Authenticate a stable account ID using the original trusted entry time.
    /// No network admission or Host grant is implied by this local operation.
    pub fn login(
        &mut self,
        id: &str,
        password: &str,
        started: Instant,
        control: &MailControl<'_>,
    ) -> Result<UserSession, &'static str> {
        let attempt = self.prepare_password_login(id, started, control)?;
        self.finish_password_login(attempt.verify(password), control)
    }

    pub(super) fn prepare_password_login(
        &mut self,
        id: &str,
        started: Instant,
        control: &MailControl<'_>,
    ) -> Result<PendingPasswordLogin, &'static str> {
        self.require_current(control)?;
        let expires = started
            .checked_add(Duration::from_secs(u64::from(
                self.active()?.budget.state.limits.session_lifetime_seconds,
            )))
            .ok_or("account_deadline")?;
        let now = Instant::now();
        if started > now || now >= expires {
            return Err("account_session_expired");
        }
        self.login_attempt(control)?;
        let active = self.active()?;
        let selected: Option<[u8; 16]> = id.strip_prefix("user:").and_then(parse_hex);
        let user = active.users.iter().find(|u| match selected {
            Some(selected) => u.id == selected,
            None => ekdys_peer::account::email::same_mailbox(u.email.as_str(), id),
        });
        Ok(PendingPasswordLogin {
            instance: active.instance.clone(),
            expires,
            user: user.filter(|u| u.enabled).map(|u| u.id),
            // Unknown and disabled accounts still perform the fixed KDF.
            material: user.map_or_else(|| Zeroizing::new([0; 64]), |u| u.material.clone()),
        })
    }

    pub(super) fn finish_password_login(
        &mut self,
        verified: VerifiedPasswordLogin,
        control: &MailControl<'_>,
    ) -> Result<UserSession, &'static str> {
        self.require_current(control)?;
        if Instant::now() >= verified.expires {
            return Err("account_session_expired");
        }
        let session = verified.session.ok_or("account_unauthorized")?;
        // Other requests can rotate credentials or retire the owner during the KDF.
        session
            .validate(self.active()?)
            .map_err(|error| match error {
                "account_session_revoked" => "account_unauthorized",
                other => other,
            })?;
        Ok(session)
    }

    /// One authorization point for a connection that releases the directory
    /// between stages. An invalid session cannot retire other connections.
    pub(super) fn current_identity<'s>(
        &mut self,
        session: &'s mut UserSession,
        control: &MailControl<'_>,
    ) -> Result<&'s UserIdentity, &'static str> {
        if session.instance.is_none() {
            return Err("account_session_closed");
        }
        self.require_current(control)
            .and_then(|()| session.validate(self.active()?))
            .inspect_err(|_| session.close())?;
        Ok(&session.identity)
    }

    /// Trusted consumer gate. Call `current` immediately before each sensitive
    /// commit/delivery; this method also checks both sides of the operation.
    /// Callback failures cannot undo effects: consumers retain unknown semantics.
    pub fn with_session<T>(
        &mut self,
        session: &mut UserSession,
        control: &MailControl<'_>,
        operation: impl FnOnce(
            &UserIdentity,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        self.with_checked_session(session, control, &|_| Ok(()), operation)
    }

    // Optional consumer policy is checked by the original session owner on
    // every `current` call. Consumers cannot substitute identity or authority.
    pub(super) fn with_checked_session<T>(
        &mut self,
        session: &mut UserSession,
        control: &MailControl<'_>,
        policy: &dyn Fn(&Active) -> Result<(), &'static str>,
        operation: impl FnOnce(
            &UserIdentity,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        self.with_active_session(session, control, policy, |_, identity, current| {
            operation(identity, current)
        })
    }

    pub(super) fn with_active_session<T>(
        &mut self,
        session: &mut UserSession,
        control: &MailControl<'_>,
        policy: &dyn Fn(&Active) -> Result<(), &'static str>,
        operation: impl FnOnce(
            &Active,
            &UserIdentity,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        if session.instance.is_none() {
            return Err("account_session_closed");
        }
        let authority_failed = Cell::new(false);
        let result = (|| {
            let active = self.active()?;
            let current = || {
                if let Err(error) = active.current(&|| check(control)) {
                    authority_failed.set(true);
                    return Err(error);
                }
                session.validate(active)?;
                policy(active)?;
                Ok(())
            };
            current()?;
            let result = operation(active, &session.identity, &current);
            let final_check = current();
            // Always observe loss of authority, including on callback failure.
            // An unknown commit from the consumer must retain its own error.
            match result {
                Err(error) => Err(error),
                Ok(value) => final_check.map(|()| value),
            }
        })();
        if result.is_err() {
            session.instance.take();
        }
        if authority_failed.get() {
            self.retire_on_failure(result)
        } else {
            result
        }
    }
}
