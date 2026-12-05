//! Own-mailbox replacement through the original session, challenge and writer.
use super::*;
use crate::accounts::{
    mail::{MailError, Recipient, VerificationMailer},
    verification::{ChallengeId, EmailChallenges, IssuedChallenge},
};
use ring::digest::{Context, SHA256};
use std::time::Duration;

/// Holds the original directory and reauthenticated password session while the
/// user checks the new mailbox. No bearer token or second account owner.
pub struct EmailChange<'a> {
    owner: &'a mut UserDirectory,
    session: &'a mut UserSession,
    index: usize,
    recipient: Zeroizing<String>,
    expires: Instant,
}
pub struct PreparedEmailChange<'a, 'c> {
    change: EmailChange<'a>,
    control: &'c MailControl<'c>,
    material: Zeroizing<[u8; 64]>,
    password: Zeroizing<String>,
    ciphertext: String,
    candidate: DirectorySelection,
}

fn binding(active: &Active, index: usize) -> [u8; 32] {
    let mut digest = Context::new(&SHA256);
    digest.update(b"Ekdys ordinary account email change binding\0\x01");
    digest.update(&active.deployment);
    digest.update(&active.history.directory_id);
    digest.update(&active.users[index].id);
    digest.update(&active.users[index].material[..32]);
    digest.finish().as_ref().try_into().expect("SHA256 size")
}

impl UserDirectory {
    pub fn prepare_email_change<'a>(
        &'a mut self,
        session: &'a mut UserSession,
        password: &str,
        recipient: Zeroizing<String>,
        control: &MailControl<'_>,
    ) -> Result<EmailChange<'a>, &'static str> {
        let started = Instant::now();
        let result = (|| {
            let index = self.reauthenticate_password(session, password, control)?;
            let mut recipient =
                Recipient::new(recipient).map_err(|_| "user_email_change_rejected")?;
            recipient.canonicalize_domain();
            let recipient = recipient.into_secret();
            if self.active()?.users.iter().any(|u| u.email == recipient) {
                return Err("user_email_change_rejected");
            }
            let expires = started
                .checked_add(Duration::from_secs(300))
                .ok_or("user_email_change_rejected")?
                .min(session.expires());
            self.require_current(control)?;
            session.password_user(self.active()?)?;
            Ok((index, recipient, expires))
        })();
        let (index, recipient, expires) = match result {
            Ok(value) => value,
            Err(error) => {
                session.close();
                return Err(error);
            }
        };
        Ok(EmailChange {
            owner: self,
            session,
            index,
            recipient,
            expires,
        })
    }
}

impl EmailChange<'_> {
    pub fn expires(&self) -> Instant {
        self.expires
    }

    fn current(&mut self, control: &MailControl<'_>) -> Result<(), &'static str> {
        let result = (|| {
            self.owner.require_current(control)?;
            self.session.password_user(self.owner.active()?)?;
            if Instant::now() >= self.expires {
                return Err("user_email_change_rejected");
            }
            // Also recheck uniqueness at each sensitive boundary.
            if self
                .owner
                .active()?
                .users
                .iter()
                .any(|u| u.email == self.recipient)
            {
                return Err("user_email_change_rejected");
            }
            Ok(())
        })();
        if result.is_err() {
            self.session.close();
        }
        result
    }

    pub fn issue(
        &mut self,
        challenges: &mut EmailChallenges,
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
    ) -> Result<IssuedChallenge, &'static str> {
        self.current(control)?;
        let active = self.owner.active()?;
        challenges.require_deployment(&active.deployment)?;
        let sending = control.until(self.expires);
        let mut issued = match challenges.issue_email_change(
            self.recipient.clone(),
            binding(active, self.index),
            mailer,
            &sending,
        ) {
            Ok(value) => value,
            Err(error) => {
                self.session.close();
                return Err(error.account_error("user_email_change_rejected"));
            }
        };
        if let Err(error) = self.current(control) {
            if error.contains("cleanup_failed") {
                return Err(error);
            }
            if matches!(issued.submission, Ok(()) | Err(MailError::DeliveryUnknown)) {
                issued.submission = Err(MailError::DeliveryUnknown);
            } else {
                return Err(error);
            }
        }
        Ok(issued)
    }
}

impl<'a> EmailChange<'a> {
    pub fn verify<'c>(
        mut self,
        challenges: &mut EmailChallenges,
        code: (ChallengeId, Zeroizing<String>),
        control: &'c MailControl<'c>,
    ) -> Result<PreparedEmailChange<'a, 'c>, &'static str> {
        let result = (|| {
            self.current(control)?;
            let active = self.owner.active()?;
            challenges.require_deployment(&active.deployment)?;
            let expires = challenges
                .verify_email_change(
                    code.0,
                    self.recipient.clone(),
                    code.1,
                    binding(active, self.index),
                    control,
                )
                .map_err(|e| e.account_error("user_email_change_rejected"))?;
            self.expires = self.expires.min(expires);
            self.current(control)?;
            let (password, material) = super::super::password::generate()?;
            self.current(control)?;
            let active = self.owner.active()?;
            if material[..32] == active.users[self.index].material[..32] {
                return Err("user_directory_random");
            }
            let revision = active
                .revision
                .checked_add(1)
                .ok_or("user_directory_exhausted")?;
            let ciphertext = active.seal(
                Edit::Email {
                    index: self.index,
                    email: &self.recipient,
                    material: &material,
                },
                revision,
            )?;
            self.current(control)?;
            Ok((password, material, ciphertext, revision))
        })();
        let (password, material, ciphertext, revision) = match result {
            Ok(value) => value,
            Err(error) => {
                self.session.close();
                return Err(error);
            }
        };
        let candidate = DirectorySelection {
            record_hash: record_hash(&ciphertext),
            revision,
        };
        Ok(PreparedEmailChange {
            change: self,
            control,
            password,
            material,
            ciphertext,
            candidate,
        })
    }
}

impl PreparedEmailChange<'_, '_> {
    pub fn candidate(&self) -> &DirectorySelection {
        &self.candidate
    }

    /// Publish email, credentials and device revocation together, then deliver
    /// the new password once. A lost delivery cannot undo the committed change.
    pub fn commit(
        mut self,
        confirmed_hash: &str,
        output: impl Write,
    ) -> Result<DirectorySelection, &'static str> {
        let mut published = false;
        let result = (|| {
            let expected = parse_hex(confirmed_hash).ok_or("user_directory_confirmation")?;
            if !hash_matches(&self.ciphertext, &expected) {
                return Err("user_directory_confirmation");
            }
            self.change.current(self.control)?;
            let session = &self.change.session;
            let expires = self.change.expires;
            self.change
                .owner
                .publish(&self.ciphertext, &self.candidate, &|active| {
                    check(self.control)?;
                    session.password_user(active)?;
                    if Instant::now() >= expires {
                        return Err("user_email_change_rejected");
                    }
                    Ok(())
                })?;
            published = true;
            let active = self.change.owner.0.as_mut().expect("published owner");
            let user = &mut active.users[self.change.index];
            let id = format!("user:{}", encode_hex(&user.id));
            user.email = std::mem::take(&mut self.change.recipient);
            user.material = self.material;
            user.devices.clear();
            self.change.session.close();
            let delivery = || {
                check(self.control)?;
                if Instant::now() >= expires {
                    return Err("user_email_change_rejected");
                }
                Ok(())
            };
            active.current(&delivery)?;
            write_credentials(&id, &self.candidate, Some(&self.password), output)
                .map_err(|()| "user_email_change_unknown")?;
            active.current(&delivery)?;
            Ok(self.candidate)
        })()
        .map_err(|error| {
            if (published || error.contains("unknown")) && !error.contains("cleanup_failed") {
                "user_email_change_unknown"
            } else {
                error
            }
        });
        self.change.session.close();
        self.change.owner.retire_on_failure(result)
    }
}
