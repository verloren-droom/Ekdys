//! Administrator-only policy changes use the original encrypted attempt ledger.
use super::*;
use crate::accounts::AdministratorSession;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserLimits {
    pub login_attempts: u8,
    pub login_window_seconds: u16,
    pub session_lifetime_seconds: u16,
}
impl Default for UserLimits {
    fn default() -> Self {
        Self {
            login_attempts: 8,
            login_window_seconds: 60,
            session_lifetime_seconds: 900,
        }
    }
}
impl UserLimits {
    pub fn validate(self) -> Result<Self, &'static str> {
        if !(1..=8).contains(&self.login_attempts) {
            return Err("user_limits_attempts_invalid");
        }
        if !(60..=300).contains(&self.login_window_seconds) {
            return Err("user_limits_window_invalid");
        }
        if !(60..=900).contains(&self.session_lifetime_seconds) {
            return Err("user_limits_session_invalid");
        }
        Ok(self)
    }
}

/// Borrows both original authorities and their deadline; no second writer.
pub struct PreparedUserLimits<'a, 'c> {
    administrator: &'a mut AdministratorSession,
    owner: &'a mut UserDirectory,
    control: &'c MailControl<'c>,
    next: budget::State,
    ciphertext: String,
    hash: String,
}
impl AdministratorSession {
    pub fn user_limits(
        &mut self,
        owner: &mut UserDirectory,
        control: &MailControl<'_>,
    ) -> Result<UserLimits, &'static str> {
        let result = (|| {
            owner.require_current(control)?;
            self.with_current(&|| check(control), |target, deployment, current| {
                let active = owner.active()?;
                active.require_administrator_target(target, deployment)?;
                active.current(current)?;
                Ok(active.budget.state.limits)
            })
        })();
        owner.retire_on_failure(result)
    }
    pub fn prepare_user_limits<'a, 'c>(
        &'a mut self,
        owner: &'a mut UserDirectory,
        limits: UserLimits,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedUserLimits<'a, 'c>, &'static str> {
        let result = (|| {
            let limits = limits.validate()?;
            owner.require_current(control)?;
            self.with_current(&|| check(control), |target, deployment, current| {
                let active = owner.active()?;
                active.require_administrator_target(target, deployment)?;
                active.current(current)?;
                let prepared = active
                    .budget
                    .prepare_limits(limits, &active.key, deployment)?;
                active.current(current)?;
                Ok(prepared)
            })
        })();
        let (next, ciphertext) = owner.retire_on_failure(result)?;
        let hash = record_hash(&ciphertext);
        Ok(PreparedUserLimits {
            administrator: self,
            owner,
            control,
            next,
            ciphertext,
            hash,
        })
    }
}
impl PreparedUserLimits<'_, '_> {
    pub fn record_hash(&self) -> &str {
        &self.hash
    }
    pub fn commit(self, confirmation: &str) -> Result<(), &'static str> {
        if confirmation != self.hash {
            return Err("user_limits_confirmation");
        }
        let owner = self.owner;
        let published = std::cell::Cell::new(false);
        let result = self.administrator.with_current(
            &|| check(self.control),
            |target, deployment, current| {
                let active = owner.0.as_mut().ok_or("user_directory_retired")?;
                active.require_administrator_target(target, deployment)?;
                active.current(current)?;
                active.publish_budget(self.next, self.ciphertext, &|| {
                    current()?;
                    check(self.control)
                })?;
                published.set(true);
                // Existing local sessions cannot acquire a longer/new policy by
                // reuse. The directory identity and credentials remain unchanged.
                active.instance = Arc::new(());
                active.current(current).map_err(|_| "user_limits_unknown")
            },
        );
        let result = result.map_err(|error| {
            if published.get() {
                if error.contains("cleanup_failed") {
                    "user_limits_unknown_cleanup_failed"
                } else {
                    "user_limits_unknown"
                }
            } else {
                error
            }
        });
        owner.retire_on_failure(result)
    }
}
