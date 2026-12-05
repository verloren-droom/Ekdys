//! Bind the original directory to an independently deployed current-state owner.
use super::*;
pub(super) use crate::current::binding::Binding;
use ekdys_peer::current::{Client, Selection};
use ring::digest::{Context, SHA256};

impl Active {
    fn snapshot(
        &self,
        directory_revision: u64,
        directory_hash: [u8; 32],
        budget_sequence: u64,
        budget_hash: [u8; 32],
    ) -> Result<Selection, &'static str> {
        snapshot(
            self.deployment,
            self.authority_instance,
            (directory_revision, directory_hash),
            (budget_sequence, budget_hash),
        )
    }
    pub(super) fn current_selection(&self) -> Result<Selection, &'static str> {
        let (sequence, hash) = self.budget.selection();
        self.snapshot(self.revision, self.hash, sequence, hash)
    }
    pub(super) fn check_authority(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if let Some(binding) = &self.current_authority {
            binding.check(self.current_selection()?, check)?;
        }
        Ok(())
    }
    pub(super) fn prepare_current(
        &self,
        selection: &DirectorySelection,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if let Some(binding) = &self.current_authority {
            let (sequence, hash) = self.budget.selection();
            let candidate = self.snapshot(
                selection.revision,
                parse_hex(&selection.record_hash).ok_or("current_candidate_invalid")?,
                sequence,
                hash,
            )?;
            binding.prepare(self.current_selection()?, candidate, check)?;
        }
        Ok(())
    }
    pub(super) fn complete_current(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if let Some(binding) = &self.current_authority {
            binding
                .complete(self.current_selection()?, check)
                .map_err(|_| "user_activation_unknown")?;
        }
        Ok(())
    }
    /// Both budget reservations and policy edits retain the original writer.
    /// The independent checker is prepared before that writer can replace data.
    pub(super) fn publish_budget(
        &mut self,
        next: budget::State,
        ciphertext: String,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.current(check)?;
        let selected = self.current_selection()?;
        if let Some(binding) = &self.current_authority {
            let candidate = self.snapshot(
                self.revision,
                self.hash,
                next.sequence(),
                parse_hex(&record_hash(&ciphertext)).expect("own digest"),
            )?;
            binding.prepare(selected, candidate, check)?;
        }
        let result = (|| {
            self.budget.publish(next, ciphertext, &|| {
                check_record(
                    &self.target,
                    &self.source,
                    &self.path,
                    &self.hash,
                    Role::UserDirectory,
                    check,
                )?;
                if let Some(binding) = &self.current_authority {
                    binding.check(selected, check)?;
                }
                Ok(())
            })?;
            if let Some(binding) = &self.current_authority {
                binding.complete(selected, check)?;
            }
            self.current(check)
        })();
        result.map_err(|error| {
            if error.contains("cleanup_failed") {
                "user_login_budget_unknown_cleanup_failed"
            } else {
                "user_login_budget_unknown"
            }
        })
    }
}

pub(super) fn snapshot(
    deployment: [u8; 32],
    instance: [u8; 32],
    (directory_revision, directory_hash): (u64, [u8; 32]),
    (budget_sequence, budget_hash): (u64, [u8; 32]),
) -> Result<Selection, &'static str> {
    let revision = directory_revision
        .checked_add(budget_sequence)
        .ok_or("current_exhausted")?;
    let mut digest = Context::new(&SHA256);
    digest.update(b"Ekdys account current snapshot\0\x01");
    digest.update(&deployment);
    digest.update(&directory_revision.to_be_bytes());
    digest.update(&directory_hash);
    digest.update(&budget_sequence.to_be_bytes());
    digest.update(&budget_hash);
    Ok(Selection {
        deployment,
        instance,
        revision,
        hash: digest.finish().as_ref().try_into().expect("SHA256 size"),
    })
}
impl UserDirectory {
    /// Public commitment for independent activation; contains no credentials.
    pub fn current_selection(
        &mut self,
        control: &MailControl<'_>,
    ) -> Result<Selection, &'static str> {
        self.require_current(control)?;
        self.active()?.current_selection()
    }
    /// Select this fresh directory instance through independent authority management,
    /// then attach its authenticated client. Failure retires the directory; no fallback.
    pub fn bind_current_authority(
        &mut self,
        client: Client,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.require_current(control)?;
        if self.active()?.current_authority.is_some() {
            return Err("current_already_bound");
        }
        self.0.as_mut().expect("active directory").current_authority = Some(Binding::new(client));
        self.require_current(control)
    }
}
