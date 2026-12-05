//! Channel-bound local authentication. No bearer, network session or Host grant.
use super::*;
use std::{
    os::unix::fs::MetadataExt,
    path::PathBuf,
    time::{Duration, Instant},
};

pub const ADMINISTRATOR_SESSION_TTL: Duration = Duration::from_secs(900);
pub const ADMINISTRATOR_SESSION_COMMANDS: usize = 32;

/// One authenticated local channel's state. Never clone, serialize or transfer
/// an authentication token. Closing or observing invalid state clears the root.
pub struct AdministratorSession {
    plan: AdministratorPlan,
    selection: Selection,
    administrator: Administrator,
    key: Option<AccountKey>,
    expires: Instant,
    pub(super) login_mailbox: Option<Zeroizing<String>>,
    pub(super) current_authority: Option<super::current::Current>,
}
struct Selection {
    path: PathBuf,
    directory: (u64, u64),
    file: (u64, u64),
    hash: [u8; 32],
}
pub(super) struct PreparedLogin {
    selection: Selection,
    administrator: Administrator,
    expires: Instant,
}
impl PreparedLogin {
    pub(super) fn enter(self, plan: AdministratorPlan, key: AccountKey) -> AdministratorSession {
        AdministratorSession {
            plan,
            selection: self.selection,
            administrator: self.administrator,
            key: Some(key),
            expires: self.expires,
            current_authority: None,
            login_mailbox: None,
        }
    }
}
fn identity(file: &File) -> Result<(u64, u64), &'static str> {
    let metadata = file.metadata().map_err(|_| "account_unavailable")?;
    Ok((metadata.dev(), metadata.ino()))
}
impl Selection {
    fn validate(&self, target: &Target, file: &File) -> Result<(), &'static str> {
        if identity(&target.directory)? != self.directory || identity(file)? != self.file {
            return Err("account_session_revoked");
        }
        Ok(())
    }
    fn read_current(&self, target: &Target) -> Result<(), &'static str> {
        let (file, ciphertext) = target.read()?;
        self.validate(target, &file)?;
        if !hash_matches(&ciphertext, &self.hash) {
            return Err("account_session_revoked");
        }
        Ok(())
    }
    fn lock_current(&self) -> Result<Target, &'static str> {
        let target = Target::open(&self.path, Role::Accounts)?;
        target.lock()?;
        self.read_current(&target)?;
        Ok(target)
    }
    fn with_current<T>(
        &self,
        expires: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
        operation: impl FnOnce(
            &Target,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        check_session(expires, check)?;
        let target = self.lock_current()?;
        let current = || {
            check_session(expires, check)?;
            self.read_current(&target)?;
            check_session(expires, check)
        };
        let result = current().and_then(|()| operation(&target, &current));
        // Observe revocation even when the consumer failed. Preserve its error,
        // particularly an unknown commit, while explicitly releasing the lease.
        let final_check = current();
        let result = result.and_then(|value| final_check.map(|()| value));
        match (result, target.release()) {
            (result, Ok(())) => result,
            (Err(code), Err(_)) if code.contains("unknown") => {
                Err("account_unknown_cleanup_failed")
            }
            (_, Err(_)) => Err("account_cleanup_failed"),
        }
    }
}
impl AdministratorPlan {
    /// Establish a local session from independent current expectations. `started`
    /// comes from the original channel entry, before password reads or KDF work.
    pub fn login(
        self,
        path: &Path,
        key: AccountKey,
        password: &str,
        started: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<AdministratorSession, &'static str> {
        Ok(self
            .prepare_login(path, &key, password, started, check)?
            .enter(self, key))
    }

    pub(super) fn prepare_login(
        &self,
        path: &Path,
        key: &AccountKey,
        password: &str,
        started: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedLogin, &'static str> {
        if started > Instant::now() {
            return Err("account_deadline");
        }
        let expires = started
            .checked_add(ADMINISTRATOR_SESSION_TTL)
            .ok_or("account_deadline")?;
        self.prepare_session(path, key, Some(password), expires, check)
    }

    pub(super) fn prepare_session(
        &self,
        path: &Path,
        key: &AccountKey,
        password: Option<&str>,
        expires: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedLogin, &'static str> {
        if let Some(password) = password {
            validate_password(password)?;
        }
        let active = || check_session(expires, check);
        active()?;
        let loaded = self.load(path, key, &active)?;
        if let Some(password) = password {
            verify_password(&*loaded.plaintext, password, &active)?;
        }
        let selection = Selection {
            path: path.to_path_buf(),
            directory: identity(&loaded.target.directory)?,
            file: identity(&loaded.file)?,
            hash: loaded.hash,
        };
        selection.read_current(&loaded.target)?;
        active()?;
        let administrator = metadata(&*loaded.plaintext, encode_hex(&loaded.hash));
        // Release verification material and the temporary lease before idle I/O.
        loaded.target.release()?;
        drop(loaded);
        Ok(PreparedLogin {
            selection,
            administrator,
            expires,
        })
    }
}
fn check_session(
    expires: Instant,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    check()?;
    if Instant::now() >= expires {
        return Err("account_session_expired");
    }
    Ok(())
}
impl AdministratorSession {
    /// Sensitive management reauthenticates the same independently selected
    /// record without copying the root or extending this session's lifetime.
    pub fn reauthenticate(
        &mut self,
        password: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let result = self.confirm_management_password(password, check);
        if result.is_err() {
            self.close();
        }
        result
    }

    pub(super) fn confirm_management_password(
        &self,
        password: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let key = self.key.as_ref().ok_or("account_session_closed")?;
        let current = || {
            check_session(self.expires, check)?;
            self.check_authority(check)
        };
        current()?;
        let loaded = self.plan.load(&self.selection.path, key, &current)?;
        self.selection.validate(&loaded.target, &loaded.file)?;
        let authenticated = verify_password(&*loaded.plaintext, password, &current);
        let released = loaded.target.release();
        released?;
        authenticated?;
        current()
    }
    /// Internal management consumer gate. No transferable proof, role string or
    /// permission can substitute for this live, independently selected session.
    pub(in crate::accounts) fn with_current<T>(
        &mut self,
        check: &dyn Fn() -> Result<(), &'static str>,
        operation: impl FnOnce(
            &Target,
            &[u8; 32],
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        if self.key.is_none() {
            return Err("account_session_closed");
        }
        let result = self.selection.with_current(
            self.expires,
            &|| self.check_authority(check),
            |target, current| operation(target, &self.plan.deployment, current),
        );
        if result.is_err() {
            self.key.take();
        }
        result
    }

    /// Public record binding for internal policy consumers; never a bearer.
    pub(in crate::accounts) fn policy_issuer(&self) -> ([u8; 16], [u8; 32]) {
        (
            parse_hex(
                self.administrator
                    .id()
                    .strip_prefix("user:")
                    .expect("administrator ID"),
            )
            .expect("administrator ID"),
            self.selection.hash,
        )
    }

    pub fn expires(&self) -> Instant {
        self.expires
    }

    /// Deliver public identity under a short current-record lease. Any failure
    /// retires this owner permanently, including failed public-result delivery.
    pub fn whoami(
        &mut self,
        output: impl Write,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if self.key.is_none() {
            return Err("account_session_closed");
        }
        let result =
            self.selection
                .with_current(self.expires, &|| self.check_authority(check), |_, _| {
                    self.administrator.deliver(output)
                });
        if result.is_err() {
            self.key.take();
        }
        result
    }

    /// Sensitive mutation always consumes the session and reauthenticates its
    /// password. Reuse the account transaction; neither success nor failure can
    /// retain the old logged-in channel after a credential change attempt.
    pub fn prepare_rotation(
        mut self,
        password: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedAdministratorChange, &'static str> {
        validate_password(password)?;
        let expires = self.expires;
        let active = || check_session(expires, check);
        self.check_authority(&active)?;
        let (key, loaded) = self.take_current(&active)?;
        let current = self.current_authority.take();
        self.plan
            .prepare_loaded_change(loaded, &key, Some(password), &active)
            .map(|prepared| prepared.expires_at(expires).with_authority(current))
    }

    /// Transfer recovery authority on this channel using the original account
    /// transaction. Login never replaces either independent signer's approval.
    /// Consumes the session on every outcome; the proposal inherits its expiry.
    pub fn prepare_recovery_rotation(
        mut self,
        replacement: RecoveryKey,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedAdministratorChange, &'static str> {
        let expires = self.expires;
        let active = || check_session(expires, check);
        self.check_authority(&active)?;
        let (key, loaded) = self.take_current(&active)?;
        let current = self.current_authority.take();
        self.plan
            .prepare_loaded_recovery_rotation(loaded, &key, replacement, &active)
            .map(|prepared| prepared.expires_at(expires).with_authority(current))
    }

    fn take_current(
        &mut self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(AccountKey, Loaded), &'static str> {
        let key = self.key.take().ok_or("account_session_closed")?;
        let loaded = self.plan.load(&self.selection.path, &key, check)?;
        self.selection.validate(&loaded.target, &loaded.file)?;
        Ok((key, loaded))
    }

    /// End this authenticated conversation while retaining the independently
    /// activated record owner. The next connection must authenticate again.
    pub(super) fn into_owner(
        mut self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<AdministratorOwner, &'static str> {
        self.whoami(std::io::sink(), check)?;
        let current = self
            .current_authority
            .take()
            .ok_or("current_binding_required")?;
        Ok(AdministratorOwner {
            plan: self.plan,
            path: self.selection.path,
            key: self.key.take().ok_or("account_session_closed")?,
            administrator: self.administrator,
            selected: current.selected,
            current: Some(current),
            login_tickets: Default::default(),
            login_mailbox: self.login_mailbox,
        })
    }

    /// No state or token survives explicit logout. Destruction also drops the
    /// sole account root, but callers should use logout on the normal path.
    pub fn logout(mut self) {
        self.close();
    }

    pub(in crate::accounts) fn close(&mut self) {
        self.key.take();
    }
}
