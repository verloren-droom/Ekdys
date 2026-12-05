//! Self-service credential replacement under the sole selected directory owner.
use super::{password::PasswordReplacement, *};

/// A private candidate retaining its original password session and deadline.
/// Preparation reserves a durable authentication attempt. The account candidate
/// and proposed password remain private until explicit commitment and delivery.
pub struct PreparedPasswordRotation<'a, 'c> {
    owner: &'a mut UserDirectory,
    session: &'a mut UserSession,
    control: &'c MailControl<'c>,
    index: usize,
    replacement: PasswordReplacement,
}
impl UserDirectory {
    pub(super) fn reauthenticate_password(
        &mut self,
        session: &mut UserSession,
        password: &str,
        control: &MailControl<'_>,
    ) -> Result<usize, &'static str> {
        self.require_current(control)?;
        let user = session.password_user(self.active()?)?;
        self.login_attempt(control)?;
        let active = self.active()?;
        let index = active
            .users
            .iter()
            .position(|u| u.id == user)
            .ok_or("account_session_revoked")?;
        let original = &active.users[index].material;
        let verified = super::super::password::verify(&original[..32], &original[32..], password);
        self.require_current(control)?;
        session.password_user(self.active()?)?;
        if !verified {
            return Err("account_unauthorized");
        }
        Ok(index)
    }

    /// Reauthenticate this password session's own ordinary identity. A device
    /// session cannot rotate credentials. The existing login budget covers the password verification cost.
    pub fn prepare_password_rotation<'a, 'c>(
        &'a mut self,
        session: &'a mut UserSession,
        password: &str,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedPasswordRotation<'a, 'c>, &'static str> {
        let candidate = match self.prepare_password_candidate(session, password, None, control) {
            Ok(value) => value,
            Err(error) => {
                session.close();
                return Err(error);
            }
        };
        Ok(candidate.bind(self, session, control))
    }

    pub(super) fn prepare_password_candidate(
        &mut self,
        session: &mut UserSession,
        password: &str,
        chosen: Option<Zeroizing<String>>,
        control: &MailControl<'_>,
    ) -> Result<RotationCandidate, &'static str> {
        let index = self.reauthenticate_password(session, password, control)?;
        let active = self.active()?;
        let replacement = PasswordReplacement::prepare(active, index, chosen, &|| {
            check(control)?;
            session.password_user(active).map(|_| ())
        })?;
        Ok(RotationCandidate {
            index,
            base: active.hash,
            replacement,
        })
    }
}

pub(super) struct RotationCandidate {
    index: usize,
    base: [u8; 32],
    replacement: PasswordReplacement,
}

impl RotationCandidate {
    pub(super) fn selection(&self) -> &DirectorySelection {
        &self.replacement.selection
    }

    pub(super) fn resume<'a, 'c>(
        self,
        owner: &'a mut UserDirectory,
        session: &'a mut UserSession,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedPasswordRotation<'a, 'c>, &'static str> {
        owner.require_current(control)?;
        let active = owner.active()?;
        if active.hash != self.base || session.password_user(active)? != active.users[self.index].id
        {
            return Err("user_directory_candidate_stale");
        }
        Ok(self.bind(owner, session, control))
    }

    fn bind<'a, 'c>(
        self,
        owner: &'a mut UserDirectory,
        session: &'a mut UserSession,
        control: &'c MailControl<'c>,
    ) -> PreparedPasswordRotation<'a, 'c> {
        PreparedPasswordRotation {
            owner,
            session,
            control,
            index: self.index,
            replacement: self.replacement,
        }
    }
}

impl PreparedPasswordRotation<'_, '_> {
    pub fn candidate(&self) -> &DirectorySelection {
        &self.replacement.selection
    }

    /// Publish once, revoke all old password/device sessions and challenges,
    /// then deliver the new credential once through the caller's secret channel.
    /// A lost delivery retains the committed candidate and returns unknown.
    pub fn commit(
        self,
        confirmed_hash: &str,
        output: impl Write,
    ) -> Result<DirectorySelection, &'static str> {
        self.commit_guarded(confirmed_hash, output, &|| Ok(()))
    }

    pub(super) fn commit_guarded(
        self,
        confirmed_hash: &str,
        output: impl Write,
        guard: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<DirectorySelection, &'static str> {
        let result = (|| {
            let expected = parse_hex(confirmed_hash).ok_or("user_directory_confirmation")?;
            if !hash_matches(&self.replacement.ciphertext, &expected) {
                return Err("user_directory_confirmation");
            }
            self.owner.publish(
                &self.replacement.ciphertext,
                &self.replacement.selection,
                &|active| {
                    check(self.control)?;
                    guard()?;
                    self.session.password_user(active).map(|_| ())
                },
            )?;
            let active = self.owner.0.as_mut().expect("published owner");
            let user = &mut active.users[self.index];
            let id = format!("user:{}", encode_hex(&user.id));
            user.material = self.replacement.material;
            user.devices.clear();
            let id_bytes = user.id;
            self.owner.revoke_login(id_bytes);
            let active = self.owner.active()?;
            // Keep the non-wrapping device counter. Reenrollment must advance it.
            self.session.close();
            // The original session has served its final purpose. This private,
            // single-use delivery is bound to the exact newly published owner.
            let delivery_current = || {
                check(self.control)?;
                guard()?;
                if Instant::now() >= self.session.expires {
                    return Err("account_session_expired");
                }
                Ok(())
            };
            active
                .current(&delivery_current)
                .map_err(|_| "user_password_rotation_unknown")?;
            write_credentials(
                &id,
                &self.replacement.selection,
                Some(&self.replacement.password),
                output,
            )
            .map_err(|()| "user_password_rotation_unknown")?;
            active
                .current(&delivery_current)
                .map_err(|_| "user_password_rotation_unknown")?;
            Ok(self.replacement.selection)
        })()
        .map_err(|error| {
            if error.contains("unknown") && !error.contains("cleanup_failed") {
                "user_password_rotation_unknown"
            } else {
                error
            }
        });
        self.session.close();
        self.owner.retire_on_failure(result)
    }
}
