//! Administrator-assisted mailbox recovery through the original directory writer.
use super::{password::PasswordReplacement, *};
use crate::accounts::{
    AdministratorSession,
    mail::{MailError, Recipient, VerificationMailer},
    verification::{ChallengeId, EmailChallenges, IssuedChallenge, VerifiedRecovery},
};
use ring::digest::{Context, SHA256};

/// Holds the original authorities, expiring single-use proof and private candidate.
pub struct PreparedUserRecovery<'a, 'c> {
    administrator: Option<&'a mut AdministratorSession>,
    owner: &'a mut UserDirectory,
    control: &'c MailControl<'c>,
    candidate: RecoveryCandidate,
}

pub(super) struct RecoveryCandidate {
    proof: VerifiedRecovery,
    index: usize,
    user: [u8; 16],
    base: [u8; 32],
    replacement: PasswordReplacement,
}

impl RecoveryCandidate {
    fn prepare(
        active: &Active,
        index: usize,
        proof: VerifiedRecovery,
        chosen: Option<Zeroizing<String>>,
        control: &MailControl<'_>,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        let replacement = PasswordReplacement::prepare(active, index, chosen, &|| {
            current()?;
            proof.require_current(&active.deployment, &binding(active, index), control)
        })?;
        Ok(Self {
            proof,
            index,
            user: active.users[index].id,
            base: active.hash,
            replacement,
        })
    }

    pub(super) fn selection(&self) -> &DirectorySelection {
        &self.replacement.selection
    }

    fn publish(
        self,
        owner: &mut UserDirectory,
        control: &MailControl<'_>,
        current: &dyn Fn() -> Result<(), &'static str>,
        submitted: impl FnOnce(),
    ) -> Result<(ActivatedUser, VerifiedRecovery), &'static str> {
        let Self {
            proof,
            index,
            user,
            base,
            replacement,
        } = self;
        let result = (|| {
            let active = owner.active()?;
            active.current(current)?;
            if active.hash != base {
                return Err("user_directory_candidate_stale");
            }
            let validate = |active: &Active| {
                current()?;
                let entry = active.users.get(index).ok_or("user_recovery_rejected")?;
                if !entry.enabled || entry.id != user {
                    return Err("user_recovery_rejected");
                }
                proof.require_current(&active.deployment, &binding(active, index), control)
            };
            validate(active)?;
            submitted();
            owner.publish(&replacement.ciphertext, &replacement.selection, &validate)?;
            let active = owner.0.as_mut().expect("published owner");
            let account = &mut active.users[index];
            account.material = replacement.material;
            account.devices.clear();
            owner.revoke_login(user);
            owner
                .active()?
                .current(&|| {
                    current()?;
                    proof.require_delivery(control)
                })
                .map_err(|_| "user_recovery_unknown")?;
            Ok((
                ActivatedUser {
                    id: format!("user:{}", encode_hex(&user)),
                    selection: replacement.selection,
                    password: Some(replacement.password),
                },
                proof,
            ))
        })();
        owner.retire_on_failure(result)
    }

    pub(super) fn finish(
        self,
        owner: &mut UserDirectory,
        control: &MailControl<'_>,
        submitted: impl FnOnce(),
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let mut output = Zeroizing::new(Vec::with_capacity(512));
        let (account, proof) = self.publish(owner, control, &|| check(control), submitted)?;
        account
            .deliver_credentials(&mut *output)
            .map_err(|_| "user_recovery_unknown")?;
        proof
            .require_delivery(control)
            .map_err(|_| "user_recovery_unknown")?;
        owner
            .require_current(control)
            .map_err(|_| "user_recovery_unknown")?;
        Ok(output)
    }
}

fn selected(active: &Active, id: &str) -> Result<usize, &'static str> {
    let id: [u8; 16] = id
        .strip_prefix("user:")
        .and_then(parse_hex)
        .ok_or("user_recovery_rejected")?;
    active
        .users
        .iter()
        .position(|user| user.id == id && user.enabled)
        .ok_or("user_recovery_rejected")
}
fn binding(active: &Active, index: usize) -> [u8; 32] {
    let mut digest = Context::new(&SHA256);
    digest.update(b"Ekdys ordinary account recovery binding\0\x01");
    digest.update(&active.history.directory_id);
    digest.update(&active.users[index].id);
    digest.update(&active.users[index].material[..32]);
    digest.finish().as_ref().try_into().expect("SHA256 size")
}

impl AdministratorSession {
    /// Display only this selected ordinary identity and its original mailbox.
    pub fn inspect_user_recovery_target(
        &mut self,
        owner: &mut UserDirectory,
        id: &str,
        mut output: impl Write,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        let result = (|| {
            owner.require_current(control)?;
            self.with_current(&|| check(control), |target, deployment, current| {
                let active = owner.active()?;
                active.require_administrator_target(target, deployment)?;
                active.current(current)?;
                let index = selected(active, id)?;
                let mut bytes = Zeroizing::new(Vec::with_capacity(512));
                #[derive(serde::Serialize)]
                struct RecoveryTarget<'a> {
                    id: &'a str,
                    email: &'a str,
                }
                serde_json::to_writer(
                    &mut *bytes,
                    &RecoveryTarget {
                        id,
                        email: active.users[index].email.as_str(),
                    },
                )
                .map_err(|_| "user_recovery_rejected")?;
                bytes.push(b'\n');
                active.current(current)?;
                output
                    .write_all(&bytes)
                    .and_then(|()| output.flush())
                    .map_err(|_| "user_recovery_rejected")?;
                active.current(current)
            })
        })();
        if result.is_err() {
            self.close();
        }
        owner.retire_on_failure(result)
    }

    /// The recipient comes only from the selected, enabled ordinary account.
    /// The original shared challenge owner reserves the single send first.
    pub fn issue_user_recovery(
        &mut self,
        owner: &mut UserDirectory,
        challenges: &mut EmailChallenges,
        id: &str,
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
    ) -> Result<IssuedChallenge, &'static str> {
        let mut issued = None;
        let result = (|| {
            owner.require_current(control)?;
            self.with_current(&|| check(control), |target, deployment, current| {
                let active = owner.active()?;
                active.require_administrator_target(target, deployment)?;
                challenges.require_deployment(deployment)?;
                active.current(current)?;
                let index = selected(active, id)?;
                issued = Some(
                    challenges
                        .issue_recovery(
                            active.users[index].email.clone(),
                            binding(active, index),
                            mailer,
                            control,
                        )
                        .map_err(|e| e.account_error("user_recovery_rejected"))?,
                );
                active.current(current)
            })
        })();
        // Source failure after possible submission cannot become "not sent".
        let failed = result.is_err();
        let possible = issued.as_ref().is_some_and(|challenge| {
            matches!(
                challenge.submission,
                Ok(()) | Err(MailError::DeliveryUnknown)
            )
        });
        let result = result.map_err(|error| {
            if possible {
                "user_recovery_unknown"
            } else {
                error
            }
        });
        let retired = owner.retire_on_failure(result);
        let outcome = match (retired, issued) {
            (Ok(()), Some(challenge)) => Ok(challenge),
            (Err(error), _) if error.contains("cleanup_failed") => Err(error),
            (Err(_), Some(mut challenge))
                if matches!(
                    challenge.submission,
                    Ok(()) | Err(MailError::DeliveryUnknown)
                ) =>
            {
                challenge.submission = Err(MailError::DeliveryUnknown);
                Ok(challenge)
            }
            (Err(error), _) => Err(error),
            _ => Err("user_recovery_rejected"),
        };
        if failed || outcome.is_err() {
            self.close();
        }
        outcome
    }

    /// `code` pairs the original correlation ID with the private mailbox code.
    /// Success consumes it before preparing any credential replacement.
    pub fn prepare_user_recovery<'a, 'c>(
        &'a mut self,
        owner: &'a mut UserDirectory,
        challenges: &mut EmailChallenges,
        id: &str,
        code: (ChallengeId, Zeroizing<String>),
        control: &'c MailControl<'c>,
    ) -> Result<PreparedUserRecovery<'a, 'c>, &'static str> {
        let result = (|| {
            owner.require_current(control)?;
            self.with_current(&|| check(control), |target, deployment, current| {
                let active = owner.active()?;
                active.require_administrator_target(target, deployment)?;
                challenges.require_deployment(deployment)?;
                active.current(current)?;
                let index = selected(active, id)?;
                let proof = challenges
                    .verify_recovery(
                        code.0,
                        active.users[index].email.clone(),
                        code.1,
                        binding(active, index),
                        control,
                    )
                    .map_err(|e| e.account_error("user_recovery_rejected"))?;
                RecoveryCandidate::prepare(active, index, proof, None, control, current)
            })
        })();
        if result.is_err() {
            self.close();
        }
        let candidate = owner.retire_on_failure(result)?;
        Ok(PreparedUserRecovery {
            administrator: Some(self),
            owner,
            control,
            candidate,
        })
    }
}

impl PreparedUserRecovery<'_, '_> {
    pub fn candidate(&self) -> &DirectorySelection {
        self.candidate.selection()
    }

    /// One publication and one secret delivery; a lost result is never retried.
    pub fn commit(
        self,
        confirmed_hash: &str,
        output: impl Write,
    ) -> Result<DirectorySelection, &'static str> {
        let Self {
            mut administrator,
            owner,
            control,
            candidate,
        } = self;
        let mut published = false;
        let result = (|| {
            if confirmed_hash != candidate.selection().record_hash() {
                return Err("user_directory_confirmation");
            }
            let execute =
                |owner: &mut UserDirectory, current: &dyn Fn() -> Result<(), &'static str>| {
                    let (account, proof) =
                        candidate.publish(owner, control, current, || published = true)?;
                    let selection = account.selection;
                    write_credentials(
                        &account.id,
                        &selection,
                        account.password.as_ref().map(|password| password.as_str()),
                        output,
                    )
                    .map_err(|()| "user_recovery_unknown")?;
                    owner.active()?.current(&|| {
                        current()?;
                        proof.require_delivery(control)
                    })?;
                    Ok(selection)
                };
            if let Some(administrator) = administrator.as_mut() {
                administrator.with_current(&|| check(control), |target, deployment, current| {
                    owner
                        .active()?
                        .require_administrator_target(target, deployment)?;
                    execute(owner, current)
                })
            } else {
                execute(owner, &|| check(control))
            }
        })();
        let result = result.map_err(|error| {
            if (published || error.contains("unknown")) && !error.contains("cleanup_failed") {
                "user_recovery_unknown"
            } else {
                error
            }
        });
        if result.is_err()
            && let Some(administrator) = administrator
        {
            administrator.close();
        }
        owner.retire_on_failure(result)
    }
}

/// One mailbox workflow; possession of this object grants no authentication.
pub struct SelfRecovery<'a> {
    owner: &'a mut UserDirectory,
    recipient: Zeroizing<String>,
    index: Option<usize>,
    binding: [u8; 32],
    expires: Instant,
}
impl UserDirectory {
    pub fn prepare_self_recovery<'a>(
        &'a mut self,
        recipient: Zeroizing<String>,
        control: &MailControl<'_>,
    ) -> Result<SelfRecovery<'a>, &'static str> {
        self.require_current(control)?;
        let mut recipient = Recipient::new(recipient).map_err(|_| "user_recovery_rejected")?;
        recipient.canonicalize_domain();
        let recipient = recipient.into_secret();
        let index = self
            .active()?
            .users
            .iter()
            .position(|user| user.enabled && user.email == recipient);
        let binding = if let Some(index) = index {
            binding(self.active()?, index)
        } else {
            let mut value = [0; 32];
            SystemRandom::new()
                .fill(&mut value)
                .map_err(|_| "user_directory_random")?;
            value
        };
        Ok(SelfRecovery {
            owner: self,
            recipient,
            index,
            binding,
            expires: Instant::now() + std::time::Duration::from_secs(300),
        })
    }
}
impl SelfRecovery<'_> {
    pub fn expires(&self) -> Instant {
        self.expires
    }
    fn current(&mut self, control: &MailControl<'_>) -> Result<(), &'static str> {
        self.owner.require_current(control)?;
        if Instant::now() >= self.expires {
            return Err("user_recovery_rejected");
        }
        if let Some(index) = self.index {
            let active = self.owner.active()?;
            if !active.users[index].enabled || binding(active, index) != self.binding {
                return Err("user_recovery_rejected");
            }
        }
        Ok(())
    }
    pub fn issue(
        &mut self,
        challenges: &mut EmailChallenges,
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
    ) -> Result<IssuedChallenge, &'static str> {
        self.current(control)?;
        challenges.require_deployment(&self.owner.active()?.deployment)?;
        let mut issued = challenges
            .issue_recovery(
                self.recipient.clone(),
                self.binding,
                mailer,
                &control.until(self.expires),
            )
            .map_err(|e| e.account_error("user_recovery_rejected"))?;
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

    pub fn verify<'a, 'c>(
        &'a mut self,
        challenges: &mut EmailChallenges,
        code: (ChallengeId, Zeroizing<String>),
        control: &'c MailControl<'c>,
    ) -> Result<PreparedUserRecovery<'a, 'c>, &'static str> {
        self.current(control)?;
        let active = self.owner.active()?;
        challenges.require_deployment(&active.deployment)?;
        let proof = challenges
            .verify_recovery(
                code.0,
                self.recipient.clone(),
                code.1,
                self.binding,
                &control.until(self.expires),
            )
            .map_err(|e| e.account_error("user_recovery_rejected"))?
            .until(self.expires);
        let index = self.index.ok_or("user_recovery_rejected")?;
        let active = self.owner.active()?;
        let candidate =
            RecoveryCandidate::prepare(active, index, proof, None, control, &|| check(control))?;
        self.current(control)?;
        Ok(PreparedUserRecovery {
            administrator: None,
            owner: &mut *self.owner,
            control,
            candidate,
        })
    }
}

/// The public listener releases the directory while waiting for the mailbox.
pub(super) struct MailboxRecovery {
    recipient: Zeroizing<String>,
    user: [u8; 16],
    binding: [u8; 32],
}

impl UserDirectory {
    pub(super) fn mailbox_recovery(
        &self,
        mailbox: &str,
    ) -> Result<Option<MailboxRecovery>, &'static str> {
        let mut recipient = Recipient::new(Zeroizing::new(mailbox.to_owned()))
            .map_err(|_| "user_recovery_rejected")?;
        recipient.canonicalize_domain();
        let recipient = recipient.into_secret();
        let active = self.active()?;
        Ok(active
            .users
            .iter()
            .position(|user| user.enabled && user.email == recipient)
            .map(|index| MailboxRecovery {
                recipient,
                user: active.users[index].id,
                binding: binding(active, index),
            }))
    }
}

impl MailboxRecovery {
    pub(super) fn issue(
        &self,
        challenges: &mut EmailChallenges,
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
    ) -> Result<IssuedChallenge, &'static str> {
        challenges
            .issue_recovery(self.recipient.clone(), self.binding, mailer, control)
            .map_err(|error| error.account_error("user_recovery_rejected"))
    }

    pub(super) fn verify(
        &self,
        owner: &mut UserDirectory,
        challenges: &mut EmailChallenges,
        id: ChallengeId,
        answer: ekdys_peer::account::email::CodeAnswer,
        control: &MailControl<'_>,
    ) -> Result<RecoveryCandidate, &'static str> {
        owner.require_current(control)?;
        let active = owner.active()?;
        challenges.require_deployment(&active.deployment)?;
        let proof = challenges
            .verify_recovery(
                id,
                self.recipient.clone(),
                answer.code,
                self.binding,
                control,
            )
            .map_err(|error| error.account_error("user_recovery_rejected"))?;
        let index = active
            .users
            .iter()
            .position(|user| user.enabled && user.id == self.user)
            .ok_or("user_recovery_rejected")?;
        RecoveryCandidate::prepare(active, index, proof, answer.password, control, &|| {
            check(control)
        })
    }
}
