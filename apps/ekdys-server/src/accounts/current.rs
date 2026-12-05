//! Administrator record binding. Credentials and transactions stay with their original owners.
use super::*;
use crate::current::binding::Binding;
use ekdys_peer::current::{Client, Selection};
use std::time::Instant;

pub(super) struct Current {
    pub selected: Selection,
    pub binding: Binding,
}
impl Current {
    pub fn check(&self, check: &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str> {
        self.binding.check(self.selected, check)
    }
}

/// A deployment-selected administrator record before any remote credential is accepted.
/// The single root moves into the original session on authentication; no cloned keys or bearer.
pub struct AdministratorOwner {
    pub(super) plan: AdministratorPlan,
    pub(super) path: std::path::PathBuf,
    pub(super) key: AccountKey,
    pub(super) administrator: Administrator,
    pub(super) selected: Selection,
    pub(super) current: Option<Current>,
    pub(super) login_mailbox: Option<Zeroizing<String>>,
    pub(super) login_tickets: super::resume::AdministratorLogins,
}
impl AdministratorPlan {
    pub fn open(
        self,
        path: &Path,
        key: AccountKey,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<AdministratorOwner, &'static str> {
        let loaded = self.load(path, &key, check)?;
        let administrator = metadata(&*loaded.plaintext, encode_hex(&loaded.hash));
        let mut instance = [0; 32];
        SystemRandom::new()
            .fill(&mut instance)
            .map_err(|_| "account_random_failed")?;
        let selected = Selection {
            deployment: self.deployment,
            instance,
            revision: administrator.credential_revision,
            hash: loaded.hash,
        };
        selected.validate()?;
        loaded.target.release()?;
        check()?;
        Ok(AdministratorOwner {
            plan: self,
            path: path.into(),
            key,
            administrator,
            selected,
            current: None,
            login_tickets: Default::default(),
            login_mailbox: None,
        })
    }
}
impl AdministratorOwner {
    pub(super) fn require_bound(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.current
            .as_ref()
            .ok_or("current_binding_required")?
            .check(check)
    }
    /// Recheck both the independently selected administrator and its original record at deferred execution.
    pub fn check_management_owner(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.require_bound(check)?;
        self.plan
            .load(&self.path, &self.key, check)?
            .target
            .release()?;
        self.require_bound(check)
    }
    /// The deployment supervisor attaches the login name to this exact owner.
    pub fn set_login_mailbox(&mut self, mailbox: Zeroizing<String>) -> Result<(), &'static str> {
        if self.login_mailbox.is_some() || !ekdys_peer::account::email::valid_mailbox(&mailbox) {
            return Err("account_mailbox_invalid");
        }
        self.login_mailbox = Some(mailbox);
        Ok(())
    }
    pub fn current_selection(&self) -> Selection {
        self.selected
    }
    pub fn id(&self) -> &str {
        self.administrator.id()
    }
    pub fn bind_current_authority(
        mut self,
        client: Client,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        if self.current.is_some() {
            return Err("current_already_bound");
        }
        let current = Current {
            selected: self.selected,
            binding: Binding::new(client),
        };
        current.check(check)?;
        // Reauthenticate the selected file after independent activation.
        let loaded = self.plan.load(&self.path, &self.key, check)?;
        loaded.target.release()?;
        current.check(check)?;
        self.current = Some(current);
        Ok(self)
    }
    pub fn login(
        self,
        password: &str,
        started: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<AdministratorSession, &'static str> {
        Self::login_selected(&mut Some(self), password, started, check)
    }

    pub(super) fn login_selected(
        owner: &mut Option<Self>,
        password: &str,
        started: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<AdministratorSession, &'static str> {
        if started > Instant::now() {
            return Err("account_deadline");
        }
        let expires = started
            .checked_add(super::ADMINISTRATOR_SESSION_TTL)
            .ok_or("account_deadline")?;
        Self::enter_selected(owner, Some(password), expires, check)
    }

    pub(super) fn enter_selected(
        owner: &mut Option<Self>,
        password: Option<&str>,
        expires: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<AdministratorSession, &'static str> {
        let selected = owner.as_ref().ok_or("account_session_closed")?;
        let current = selected
            .current
            .as_ref()
            .ok_or("current_binding_required")?;
        let prepared = selected.plan.prepare_session(
            &selected.path,
            &selected.key,
            password,
            expires,
            &|| current.check(check),
        )?;
        current.check(check)?;
        let selected = owner.take().ok_or("account_session_closed")?;
        let mut session = prepared.enter(selected.plan, selected.key);
        session.current_authority = selected.current;
        session.login_mailbox = selected.login_mailbox;
        Ok(session)
    }

    /// Recovery still requires the original independent signature at commit.
    /// Binding current state does not grant recovery approval or reveal the old password.
    pub fn prepare_recovery(
        self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedAdministratorChange, &'static str> {
        let current = self.current.ok_or("current_binding_required")?;
        let prepared = self
            .plan
            .prepare_change(&self.path, self.key, None, &|| current.check(check))?;
        current.check(check)?;
        Ok(prepared.with_authority(Some(current)))
    }
}

impl AdministratorSession {
    pub(super) fn check_authority(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        check()?;
        if let Some(current) = &self.current_authority {
            current.check(check)?;
        }
        check()
    }
    pub fn has_current_authority(&self) -> bool {
        self.current_authority.is_some()
    }
}
