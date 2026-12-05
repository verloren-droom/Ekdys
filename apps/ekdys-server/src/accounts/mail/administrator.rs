//! Local administrator's single-mail verification, never a public send route.
use super::{MailControl, MailError, VerificationMailer};
use crate::accounts::{
    AdministratorSession,
    verification::{EmailChallenges, IssuedChallenge},
};
use zeroize::Zeroizing;

impl AdministratorSession {
    /// Test the selected registration sender under the original live account
    /// selection. The caller separately confirms the target and permits at most
    /// one call. It must not use a fresh challenge owner as a public rate limiter.
    /// Losing authorization after possible submission keeps the same Unknown
    /// challenge; this function never retries, creates an account or grants a role.
    pub fn issue_mail_test(
        &mut self,
        challenges: &mut EmailChallenges,
        recipient: Zeroizing<String>,
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
    ) -> Result<IssuedChallenge, &'static str> {
        self.issue_registration(challenges, recipient, mailer, control)
    }

    /// Local administrator enrollment uses the same challenge, sender and
    /// quotas. Email verification and directory activation remain separate.
    pub fn issue_registration(
        &mut self,
        challenges: &mut EmailChallenges,
        recipient: Zeroizing<String>,
        mailer: &VerificationMailer,
        control: &MailControl<'_>,
    ) -> Result<IssuedChallenge, &'static str> {
        let check = || control.check().map_err(|_| "account_mail_control");
        let mut issued = None;
        let outcome = self.with_current(&check, |_, deployment, current| {
            challenges.require_deployment(deployment)?;
            current()?;
            issued = Some(
                challenges
                    .issue(recipient, mailer, control)
                    .map_err(|e| e.account_error("account_mail_test_rejected"))?,
            );
            Ok(())
        });
        match (outcome, issued) {
            (Ok(()), Some(challenge)) => Ok(challenge),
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
            _ => Err("account_mail_test_rejected"),
        }
    }
}
