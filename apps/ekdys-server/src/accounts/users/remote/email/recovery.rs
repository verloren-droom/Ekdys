//! Public ordinary-account recovery on the admitted mailbox listener.
use super::*;
use crate::accounts::{users::recovery::MailboxRecovery, verification::ChallengeId};

// The admitted request has a 15-second transport limit. Keep the SMTP work
// inside the common response window, with time left for the reply.
const ACK_DELAY: Duration = Duration::from_secs(10);
const RESPONSE_MARGIN: Duration = Duration::from_millis(500);

pub(super) struct Recovery {
    pending: Option<(MailboxRecovery, ChallengeId)>,
    expires: Instant,
    attempts: u8,
}

impl Recovery {
    pub(super) fn expires(&self) -> Instant {
        self.expires
    }
}

impl DirectoryAccess<'_> {
    pub(super) fn start_recovery(
        &mut self,
        request: &protocol::Request<'_>,
        challenges: &mut EmailChallenges,
        mailer: &VerificationMailer,
        operation: &MailControl<'_>,
        workflow: &MailControl<'_>,
    ) -> Result<Recovery, &'static str> {
        let now = Instant::now();
        let (lifetime, attempts) = if mailer.is_configured() {
            let limits = mailer.challenge_limits()?;
            (
                Duration::from_secs(u64::from(limits.challenge_lifetime_seconds)),
                limits.challenge_attempts,
            )
        } else {
            (protocol::LIFETIME, protocol::MAX_CODE_ATTEMPTS)
        };
        let expires = workflow.deadline().min(now + lifetime);
        let release = (now + ACK_DELAY).min(operation.deadline() - RESPONSE_MARGIN);
        let send = operation.until(release - RESPONSE_MARGIN);
        if send.deadline() <= now {
            return Err("account_email_expired");
        }
        let target = self.with(&send, |owner| {
            owner.admit_mailbox_request(request, challenges, &send)?;
            owner.mailbox_recovery(request.email)
        });
        let pending = match target {
            Ok(Some(target)) => match target.issue(challenges, mailer, &send) {
                Ok(issued)
                    if matches!(issued.submission, Ok(()) | Err(MailError::DeliveryUnknown)) =>
                {
                    Some((target, issued.id))
                }
                Ok(_) | Err("user_recovery_rejected" | "mail_budget_limited") => None,
                Err(error) => return Err(error),
            },
            Ok(None) | Err("user_login_rate_limited" | "user_recovery_rejected") => None,
            Err(error) => return Err(error),
        };
        // SMTP result and account existence never change the visible reply.
        wait_until(release, operation)?;
        self.with(operation, |owner| owner.require_current(operation))?;
        Ok(Recovery {
            pending,
            expires,
            attempts,
        })
    }

    pub(super) fn finish_recovery(
        &mut self,
        service: &mut Service<'_>,
        flow: &Flow<'_>,
        challenges: &mut EmailChallenges,
        recovery: Recovery,
        observe: &mut impl FnMut(&Candidate, PasswordChangePhase) -> Result<(), &'static str>,
    ) -> Result<bool, &'static str> {
        let verification = OnceCell::new();
        let mut attempts = recovery.attempts;
        let ready = wait_for_code(
            service,
            flow,
            protocol::Operation::Recover,
            |code, control| {
                attempts -= 1;
                let release = Instant::now() + RESPONSE_MARGIN;
                let prepared = self.with(&control, |owner| {
                    owner.require_current(&control)?;
                    let (target, id) = recovery.pending.as_ref().ok_or("user_recovery_rejected")?;
                    target.verify(owner, challenges, *id, code, &control)
                });
                match prepared {
                    Ok(prepared) => {
                        let value = candidate(prepared.selection());
                        verification
                            .set(control)
                            .map_err(|_| "account_email_state")?;
                        Ok(CodeAttempt::Verified((prepared, value)))
                    }
                    Err("user_recovery_rejected" | "mail_verification_limited") => {
                        wait_until(release, &control)?;
                        Ok(CodeAttempt::Rejected(if attempts == 0 {
                            protocol::CodeRejection::Ended
                        } else {
                            protocol::CodeRejection::Retry
                        }))
                    }
                    Err(error) => Err(error),
                }
            },
            observe,
        )?;
        let Some((prepared, value)) = ready else {
            return Ok(false);
        };
        let control = verification.get().ok_or("account_email_state")?;
        confirm(
            service,
            flow,
            control,
            &value,
            |_, submitted| {
                self.with(control, |owner| {
                    prepared.finish(owner, control, || submitted.set(true))
                })
            },
            observe,
        )?;
        Ok(true)
    }
}

fn wait_until(release: Instant, control: &MailControl<'_>) -> Result<(), &'static str> {
    loop {
        control.check().map_err(|error| match error {
            MailError::Deadline => "account_email_expired",
            _ => "account_email_cancelled",
        })?;
        let Some(wait) = release.checked_duration_since(Instant::now()) else {
            return Ok(());
        };
        std::thread::sleep(wait.min(Duration::from_millis(50)));
    }
}
