//! Exact shared preview policy. Host permission and private user data stay separate.
use super::*;
use crate::accounts::AdministratorSession;
use ekdys_package::Package;
use ekdys_peer::account::media::Request;
use ekdys_storage::{Context, Store};
use ring::digest::{Context as Digest, SHA256};
use std::time::Duration;

/// Constructed by trusted deployment assembly from admitted, immutable inputs.
/// A digest, client request or administrator role alone cannot construct it.
pub struct SharedMediaObject {
    context: Context,
    request: Request,
    digest: [u8; 32],
}
impl SharedMediaObject {
    pub fn new(package: &Package, store: &Store, request: Request) -> Result<Self, &'static str> {
        let context = store.context();
        if context.plugin() != package.manifest().name
            || !context.namespace().starts_with("media:")
            || context.namespace().len() == 6
        {
            return Err("user_media_object_invalid");
        }
        let mut digest = Digest::new(&SHA256);
        digest.update(b"Ekdys shared media.preview\0\x01");
        digest.update(package.sha256());
        digest.update(context.store_id());
        for field in [
            context.plugin().as_bytes(),
            context.namespace().as_bytes(),
            &request.bytes(),
        ] {
            digest.update(&(field.len() as u32).to_be_bytes());
            digest.update(field);
        }
        Ok(Self {
            context: context.clone(),
            request,
            digest: digest.finish().as_ref().try_into().expect("SHA256"),
        })
    }

    pub(in crate::accounts::users) fn validate(
        &self,
        store: &Store,
        request: &Request,
    ) -> Result<(), &'static str> {
        if store.context() != &self.context || request != &self.request {
            return Err("user_media_object_mismatch");
        }
        Ok(())
    }
}

pub enum MediaPermissionChange {
    Grant { seconds: u16 },
    Revoke,
}

/// Exclusive original owner borrows; no second file, writer or authorization table.
pub struct PreparedMediaPermission<'a, 'c> {
    administrator: &'a mut AdministratorSession,
    owner: &'a mut UserDirectory,
    control: &'c MailControl<'c>,
    entry: Entry,
    ciphertext: String,
    candidate: DirectorySelection,
}

fn now(active: &Active) -> Result<u64, &'static str> {
    let now = active.budget.now()?;
    if now < active.history.archived_millis
        || active.permissions.last().is_some_and(|e| now < e.issued)
    {
        return Err("user_media_permission_clock_invalid");
    }
    Ok(now)
}

impl AdministratorSession {
    pub fn prepare_media_permission<'a, 'c>(
        &'a mut self,
        owner: &'a mut UserDirectory,
        user: &str,
        object: &SharedMediaObject,
        change: MediaPermissionChange,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedMediaPermission<'a, 'c>, &'static str> {
        owner.require_current(control)?;
        let user: [u8; 16] = user
            .strip_prefix("user:")
            .and_then(parse_hex)
            .ok_or("user_directory_user_invalid")?;
        let lifetime = match change {
            MediaPermissionChange::Grant { seconds } if (1..=900).contains(&seconds) => {
                u64::from(seconds) * 1000
            }
            MediaPermissionChange::Grant { .. } => {
                return Err("user_media_permission_lifetime_invalid");
            }
            MediaPermissionChange::Revoke => 0,
        };
        let (issuer, issuer_hash) = self.policy_issuer();
        let (entry, ciphertext) =
            self.with_current(&|| check(control), |target, deployment, current| {
                let active = owner.active()?;
                active.require_administrator_target(target, deployment)?;
                active.current(current)?;
                let selected = active
                    .users
                    .iter()
                    .find(|u| u.id == user && u.enabled)
                    .ok_or("user_directory_user_invalid")?;
                if active.permissions.len() == CAPACITY {
                    return Err("user_media_permission_history_full");
                }
                if lifetime == 0
                    && active
                        .permissions
                        .iter()
                        .rev()
                        .find(|e| e.user == user && e.object == object.digest)
                        .is_none_or(|e| !e.granted)
                {
                    return Err("user_media_permission_revoked");
                }
                let issued = now(active)?;
                let entry = Entry {
                    revision: active
                        .revision
                        .checked_add(1)
                        .ok_or("user_directory_exhausted")?,
                    user,
                    credential: Zeroizing::new(
                        selected.material[..32].try_into().expect("password salt"),
                    ),
                    issuer,
                    issuer_hash,
                    object: object.digest,
                    issued,
                    expires: issued
                        .checked_add(lifetime)
                        .ok_or("user_media_permission_clock_invalid")?,
                    granted: lifetime != 0,
                };
                let ciphertext = active.seal(Edit::Permission(&entry), entry.revision)?;
                active.current(current)?;
                Ok((entry, ciphertext))
            })?;
        let candidate = DirectorySelection {
            record_hash: record_hash(&ciphertext),
            revision: entry.revision,
        };
        Ok(PreparedMediaPermission {
            administrator: self,
            owner,
            control,
            entry,
            ciphertext,
            candidate,
        })
    }
}

impl PreparedMediaPermission<'_, '_> {
    pub fn candidate(&self) -> &DirectorySelection {
        &self.candidate
    }

    pub fn commit(self, confirmation: &str) -> Result<DirectorySelection, &'static str> {
        if confirmation != self.candidate.record_hash() {
            return Err("user_directory_confirmation");
        }
        let mut published = false;
        let result = self.administrator.with_current(
            &|| check(self.control),
            |target, deployment, current| {
                let active = self.owner.active()?;
                active.require_administrator_target(target, deployment)?;
                if now(active)? >= self.entry.expires && self.entry.granted {
                    return Err("user_media_permission_expired");
                }
                self.owner
                    .publish(&self.ciphertext, &self.candidate, &|active| {
                        check(self.control)?;
                        current()?;
                        if self.entry.granted && now(active)? >= self.entry.expires {
                            return Err("user_media_permission_expired");
                        }
                        Ok(())
                    })?;
                published = true;
                Ok(())
            },
        );
        let result = if published && result.is_err() {
            Err("user_media_permission_unknown")
        } else {
            result
        };
        self.owner.retire_on_failure(result)?;
        self.owner
            .0
            .as_mut()
            .expect("retained directory")
            .permissions
            .push(self.entry);
        Ok(self.candidate)
    }
}

impl UserDirectory {
    /// Returns only a process-local deadline. Original directory and issuer
    /// gates must surround its entire use; this value is not an authority token.
    pub(in crate::accounts::users) fn media_permission_deadline(
        &self,
        user: &[u8; 16],
        object: &SharedMediaObject,
        issuer: &([u8; 16], [u8; 32]),
    ) -> Result<Instant, &'static str> {
        self.active()?
            .media_permission_deadline(user, object, issuer)
    }
}

impl Active {
    pub(in crate::accounts::users) fn media_permission_deadline(
        &self,
        user: &[u8; 16],
        object: &SharedMediaObject,
        issuer: &([u8; 16], [u8; 32]),
    ) -> Result<Instant, &'static str> {
        let active = self;
        let now = now(active)?;
        let entry = active
            .permissions
            .iter()
            .rev()
            .find(|e| &e.user == user && e.object == object.digest)
            .ok_or("user_media_permission_denied")?;
        if !entry.granted {
            return Err("user_media_permission_revoked");
        }
        if (entry.issuer, entry.issuer_hash) != *issuer {
            return Err("user_media_permission_issuer_changed");
        }
        let selected = active
            .users
            .iter()
            .find(|u| &u.id == user && u.enabled)
            .ok_or("user_directory_user_invalid")?;
        if selected.material[..32] != entry.credential[..] {
            return Err("user_media_permission_credential_changed");
        }
        if now >= entry.expires {
            return Err("user_media_permission_expired");
        }
        Instant::now()
            .checked_add(Duration::from_millis(entry.expires - now))
            .ok_or("user_media_permission_clock_invalid")
    }
}
