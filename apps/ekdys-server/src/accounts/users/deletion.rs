//! Account directory ownership for a bounded, resumable erasure workflow.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeletionStatus {
    Pending = 1,
    Deleted = 2,
}

impl DeletionStatus {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Pending => "deletion_pending",
            Self::Deleted => "deleted",
        }
    }
}

pub(super) fn encode(
    statuses: &BTreeMap<[u8; 16], DeletionStatus>,
    edit: &Edit<'_>,
    bytes: &mut [u8],
) {
    let mut rows = bytes.as_chunks_mut::<DELETION_ROW_BYTES>().0.iter_mut();
    let mut inserted = None;
    if let Edit::BeginDeletion(id) = edit {
        inserted = Some(*id);
    }
    let mut write = |id: [u8; 16], status: DeletionStatus| {
        let row = rows.next().expect("one slot per deletion status");
        row[..16].copy_from_slice(&id);
        row[16] = status as u8;
    };
    for (&id, &status) in statuses {
        if let Some(new) = inserted.filter(|new| *new < id) {
            write(new, DeletionStatus::Pending);
            inserted = None;
        }
        write(
            id,
            if matches!(edit, Edit::CompleteDeletion(selected) if *selected == id) {
                DeletionStatus::Deleted
            } else {
                status
            },
        );
    }
    if let Some(id) = inserted {
        write(id, DeletionStatus::Pending);
    }
}

pub(super) fn decode(
    bytes: &[u8],
    users: &[User],
    revision: u64,
) -> Result<BTreeMap<[u8; 16], DeletionStatus>, &'static str> {
    let invalid = "user_directory_invalid";
    let (rows, extra) = bytes.as_chunks::<DELETION_ROW_BYTES>();
    if !extra.is_empty() || rows.len() > DELETION_CAPACITY {
        return Err(invalid);
    }
    let mut statuses = BTreeMap::new();
    let mut previous = [0; 16];
    let mut minimum_revision = users.len() as u64;
    for row in rows {
        let id = row[..16].try_into().map_err(|_| invalid)?;
        if id <= previous || users.iter().any(|user| user.id == id) {
            return Err(invalid);
        }
        let status = match row[16] {
            1 => DeletionStatus::Pending,
            2 => DeletionStatus::Deleted,
            _ => return Err(invalid),
        };
        minimum_revision += if status == DeletionStatus::Pending {
            2
        } else {
            3
        };
        statuses.insert(id, status);
        previous = id;
    }
    if revision < minimum_revision {
        return Err(invalid);
    }
    Ok(statuses)
}

impl UserDirectory {
    /// The coordinator holds its data-owner guard through revocation and retains the
    /// candidate selection independently before publication for crash reconciliation.
    pub fn begin_account_deletion<G>(
        &mut self,
        session: &mut UserSession,
        confirmed_id: &str,
        password: &str,
        control: &MailControl<'_>,
        preflight: impl FnOnce(&str) -> Result<G, &'static str>,
        retain_candidate: impl FnOnce(&DirectorySelection) -> Result<(), &'static str>,
    ) -> Result<DirectorySelection, &'static str> {
        if ekdys_core::encoding::parse_user_id(confirmed_id)
            != Some(session.password_user(self.active()?)?)
        {
            return Err("account_deletion_target_changed");
        }
        let index = self.reauthenticate_password(session, password, control)?;
        let active = self.active()?;
        if active.history.deletions.len() == DELETION_CAPACITY {
            return Err("account_deletion_capacity");
        }
        let user = active.users[index].id;
        let id = format!("user:{}", encode_hex(&user));
        let directory = active
            .target
            .directory
            .try_clone()
            .map_err(|_| "account_unavailable")?;
        let _data_guard = preflight(&id)?;
        profile::write_policy(&directory, profile::Profiles::LOCK, || {
            let active = self.active()?;
            profile::validate_deletion_locked(active, &id, &|| {
                check(control)?;
                session.validate(active)
            })?;
            let selection =
                self.publish_deletion(Edit::BeginDeletion(user), retain_candidate, &|active| {
                    check(control)?;
                    session.validate(active)
                })?;
            let active = self.0.as_mut().expect("retained directory owner");
            active.users.remove(index);
            active.permissions.retain(|entry| entry.user != user);
            active
                .history
                .deletions
                .insert(user, DeletionStatus::Pending);
            active.presence.get_mut().remove_user(&id);
            profile::clear_preview(active, &id);
            self.revoke_login(user);
            session.close();
            Ok(selection)
        })
    }

    /// Retry only after an explicit current-state check has confirmed Pending.
    /// The coordinator observes all plugin owners before finalizing the account.
    pub fn complete_account_deletion<G>(
        &mut self,
        id: &str,
        control: &MailControl<'_>,
        confirm_data_removed: impl FnOnce(&str) -> Result<G, &'static str>,
        retain_candidate: impl FnOnce(&DirectorySelection) -> Result<(), &'static str>,
    ) -> Result<DirectorySelection, &'static str> {
        let user = ekdys_core::encoding::parse_user_id(id).ok_or("account_deletion_invalid")?;
        self.require_current(control)?;
        let active = self.active()?;
        if active.history.deletions.get(&user) != Some(&DeletionStatus::Pending) {
            return Err("account_deletion_not_pending");
        }
        let _data_guard = confirm_data_removed(id)?;
        profile::remove_for_deletion(active, id, &|| active.current(&|| check(control)))?;
        let selection =
            self.publish_deletion(Edit::CompleteDeletion(user), retain_candidate, &|_| {
                check(control)
            })?;
        self.0
            .as_mut()
            .expect("retained directory owner")
            .history
            .deletions
            .insert(user, DeletionStatus::Deleted);
        Ok(selection)
    }

    fn publish_deletion(
        &mut self,
        edit: Edit<'_>,
        retain_candidate: impl FnOnce(&DirectorySelection) -> Result<(), &'static str>,
        check: &dyn Fn(&Active) -> Result<(), &'static str>,
    ) -> Result<DirectorySelection, &'static str> {
        let active = self.active()?;
        active.current(&|| check(active))?;
        let revision = active
            .revision
            .checked_add(1)
            .ok_or("user_directory_exhausted")?;
        let ciphertext = active.seal(edit, revision)?;
        let candidate = DirectorySelection {
            record_hash: record_hash(&ciphertext),
            revision,
        };
        retain_candidate(&candidate)?;
        active.current(&|| check(active))?;
        let result = self.publish(&ciphertext, &candidate, check);
        self.retire_on_failure(result)?;
        Ok(candidate)
    }
}
