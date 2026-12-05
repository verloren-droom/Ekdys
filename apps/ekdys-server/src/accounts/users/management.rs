//! Same-deployment administrator changes reuse the sole directory transaction.
use super::*;
use crate::accounts::AdministratorSession;

/// An administrator-selected, create-only directory using the original owner.
pub struct PreparedUserDirectory<'a, 'c> {
    administrator: &'a mut AdministratorSession,
    prepared: PreparedDirectory<'c>,
}

/// A locally approved registration still requires the original email proof.
pub struct PreparedUserActivation<'a, 'c> {
    administrator: &'a mut AdministratorSession,
    prepared: PreparedActivation<'a, 'c>,
}
impl PreparedUserActivation<'_, '_> {
    pub fn candidate(&self) -> &ActivatedUser {
        self.prepared.candidate()
    }

    pub fn commit(self, confirmed_hash: &str) -> Result<ActivatedUser, &'static str> {
        if confirmed_hash != self.prepared.candidate().selection().record_hash() {
            return Err("user_directory_confirmation");
        }
        let PreparedActivation {
            control,
            owner,
            activation,
        } = self.prepared;
        let published = std::cell::Cell::new(false);
        let result = self
            .administrator
            .with_current(&|| check(control), |_, _, current| {
                let activated = activation.commit(owner, control, current, || {})?;
                published.set(true);
                Ok(activated)
            });
        let result = if result.is_err() && published.get() {
            Err("user_activation_unknown")
        } else {
            result
        };
        owner.retire_on_failure(result)
    }
}
impl PreparedUserDirectory<'_, '_> {
    pub fn selection(&self) -> &DirectorySelection {
        self.prepared.selection()
    }

    pub fn commit(self, confirmed_hash: &str) -> Result<UserDirectory, &'static str> {
        if confirmed_hash != self.prepared.selection().record_hash() {
            return Err("user_directory_confirmation");
        }
        let control = self.prepared.control;
        let mut opened = None;
        let result = self
            .administrator
            .with_current(&|| check(control), |_, _, current| {
                opened = Some(self.prepared.commit_checked(current)?);
                Ok(())
            });
        match (result, opened) {
            (Ok(()), Some(owner)) => Ok(owner),
            (Err(_), Some(owner)) => match owner.close() {
                Ok(()) => Err("user_activation_unknown"),
                Err(_) => Err("account_unknown_cleanup_failed"),
            },
            (Err(error), None) => Err(error),
            (Ok(()), None) => unreachable!("successful initialization returned its owner"),
        }
    }
}

/// Retains both authorities and the original control until explicit commitment.
/// Only a live administrator can create one; no user/role/grant substitution.
pub struct PreparedUserDisablement<'a, 'c> {
    administrator: &'a mut AdministratorSession,
    owner: &'a mut UserDirectory,
    control: &'c MailControl<'c>,
    index: usize,
    ciphertext: String,
    candidate: DirectorySelection,
}
impl AdministratorSession {
    /// Explicitly finish a selected empty directory. Never resets a used
    /// ledger, replaces a file, or repairs an activated account directory.
    pub fn finish_user_initialization(
        &mut self,
        path: &Path,
        expected_hash: &str,
        key: UserDirectoryKey,
        control: &MailControl<'_>,
    ) -> Result<UserDirectory, &'static str> {
        let mut opened = None;
        let result = self.with_current(&|| check(control), |target, deployment, current| {
            opened = Some(UserDirectory::open_checked(
                path,
                &encode_hex(deployment),
                expected_hash,
                key,
                control,
                true,
                &|account, selected| {
                    if selected != deployment {
                        return Err("user_directory_deployment_invalid");
                    }
                    account.require_separate_directory(&target.directory)?;
                    current()
                },
            )?);
            Ok(())
        });
        match (result, opened) {
            (Ok(()), Some(owner)) => Ok(owner),
            (Err(error), Some(owner)) => match owner.close() {
                Ok(()) => Err(initialization_error(error)),
                Err(_) => Err("user_directory_initialization_unknown_cleanup_failed"),
            },
            (Err(error), None) => Err(error),
            (Ok(()), None) => unreachable!("successful finish returned owner"),
        }
    }

    /// Consume a just-activated credential only while both original owners
    /// remain current. Delivery cannot be undone and all failure is unknown.
    pub fn deliver_user_credentials(
        &mut self,
        owner: &mut UserDirectory,
        activated: ActivatedUser,
        output: impl Write,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        let result = self
            .with_current(&|| check(control), |target, deployment, current| {
                let active = owner.active()?;
                if deployment != &active.deployment
                    || activated.selection.record_hash != encode_hex(&active.hash)
                    || !active
                        .users
                        .iter()
                        .any(|u| activated.id == format!("user:{}", encode_hex(&u.id)) && u.enabled)
                {
                    return Err("user_activation_unknown");
                }
                active
                    .target
                    .require_separate_directory(&target.directory)?;
                active.current(current)?;
                activated.deliver_credentials(output)?;
                active.current(current)
            })
            .map_err(|_| "user_activation_unknown");
        owner.retire_on_failure(result)
    }

    pub fn prepare_user_activation<'a, 'c>(
        &'a mut self,
        owner: &'a mut UserDirectory,
        verified: VerifiedRegistration,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedUserActivation<'a, 'c>, &'static str> {
        owner.require_current(control)?;
        let prepared = self.with_current(&|| check(control), |target, deployment, current| {
            if deployment != &owner.active()?.deployment {
                return Err("user_directory_deployment_invalid");
            }
            owner
                .active()?
                .target
                .require_separate_directory(&target.directory)?;
            current()?;
            owner.prepare_activation(verified, control)
        })?;
        Ok(PreparedUserActivation {
            administrator: self,
            prepared,
        })
    }

    /// Only this authenticated administrator chooses a new directory for its
    /// own deployment. No directory is created until exact confirmation.
    pub fn prepare_user_directory<'a, 'c>(
        &'a mut self,
        path: &Path,
        key: UserDirectoryKey,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedUserDirectory<'a, 'c>, &'static str> {
        let prepared = self.with_current(&|| check(control), |target, deployment, current| {
            let prepared =
                UserDirectory::prepare_initialization(path, &encode_hex(deployment), key, control)?;
            prepared
                .target
                .require_separate_directory(&target.directory)?;
            current()?;
            Ok(prepared)
        })?;
        Ok(PreparedUserDirectory {
            administrator: self,
            prepared,
        })
    }

    /// Permanently disable an ordinary account in the selected directory.
    /// Preparation writes nothing. Keep the exact candidate before confirming.
    pub fn prepare_user_disablement<'a, 'c>(
        &'a mut self,
        owner: &'a mut UserDirectory,
        id: &str,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedUserDisablement<'a, 'c>, &'static str> {
        owner.require_current(control)?;
        let user: [u8; 16] = id
            .strip_prefix("user:")
            .and_then(parse_hex)
            .ok_or("user_directory_user_invalid")?;
        let (index, ciphertext, revision) =
            self.with_current(&|| check(control), |target, deployment, current| {
                let active = owner.active()?;
                active.require_administrator_target(target, deployment)?;
                active.current(current)?;
                let index = active
                    .users
                    .iter()
                    .position(|u| u.id == user)
                    .ok_or("user_directory_user_invalid")?;
                if !active.users[index].enabled {
                    return Err("user_directory_user_disabled");
                }
                let revision = active
                    .revision
                    .checked_add(1)
                    .ok_or("user_directory_exhausted")?;
                let ciphertext = active.seal(Edit::Disable(index), revision)?;
                Ok((index, ciphertext, revision))
            })?;
        let candidate = DirectorySelection {
            record_hash: record_hash(&ciphertext),
            revision,
        };
        Ok(PreparedUserDisablement {
            administrator: self,
            owner,
            control,
            index,
            ciphertext,
            candidate,
        })
    }
}
impl PreparedUserDisablement<'_, '_> {
    pub fn candidate(&self) -> &DirectorySelection {
        &self.candidate
    }
    pub fn commit(self, confirmed_hash: &str) -> Result<DirectorySelection, &'static str> {
        let mut published = false;
        let result = (|| {
            let expected = parse_hex(confirmed_hash).ok_or("user_directory_confirmation")?;
            if !hash_matches(&self.ciphertext, &expected) {
                return Err("user_directory_confirmation");
            }
            self.administrator.with_current(
                &|| check(self.control),
                |_, deployment, current| {
                    if deployment != &self.owner.active()?.deployment {
                        return Err("user_directory_deployment_invalid");
                    }
                    self.owner
                        .publish(&self.ciphertext, &self.candidate, &|_| {
                            check(self.control)?;
                            current()
                        })?;
                    published = true;
                    Ok(())
                },
            )?;
            let user = &mut self.owner.0.as_mut().expect("retained owner").users[self.index];
            user.enabled = false;
            user.devices.retain(Device::is_signing_key);
            Ok(self.candidate)
        })();
        let result = if published && result.is_err() {
            Err("user_activation_unknown")
        } else {
            result
        };
        self.owner.retire_on_failure(result)
    }
}
