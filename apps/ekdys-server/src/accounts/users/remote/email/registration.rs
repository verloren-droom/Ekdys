//! Public and admitted-client registration use the same approval and activation.
use super::*;
use crate::accounts::{
    registration::{Decision, RegistrationAction},
    verification::{IssuedChallenge, VerificationError},
};
use ekdys_peer::account::registration::{MailTemplate, Status};

enum RegistrationReply {
    Status(Status),
    Wait,
    Send(Option<MailTemplate>),
}

impl DirectoryAccess<'_> {
    pub(super) fn start_registration(
        &mut self,
        request: &protocol::Request<'_>,
        applicant: [u8; 32],
        flow: &[u8; 16],
        deadline: Instant,
        (challenges, mailer, approvals): (
            &mut EmailChallenges,
            &VerificationMailer,
            &RegistrationApprovals,
        ),
        control: &MailControl<'_>,
    ) -> Result<(Zeroizing<Vec<u8>>, Option<IssuedChallenge>), &'static str> {
        let reply = self.with(control, |owner| {
            owner.admit_mailbox_request(request, challenges, control)?;
            let active = owner.active()?;
            let current = || active.current(&|| check(control));
            let directory = active.history.directory_id;
            match request.operation {
                protocol::Operation::RegistrationStatus => approvals
                    .status(
                        directory,
                        applicant,
                        request.email,
                        Some(&active.target.directory),
                        &current,
                    )
                    .map(RegistrationReply::Status)
                    .or_else(|error| {
                        if error == "account_busy" {
                            Ok(RegistrationReply::Wait)
                        } else {
                            Err(error)
                        }
                    }),
                protocol::Operation::Register | protocol::Operation::RegistrationApplication => {
                    let apply = request.operation == protocol::Operation::RegistrationApplication;
                    let action = if apply {
                        RegistrationAction::Apply
                    } else {
                        RegistrationAction::SendCode
                    };
                    match approvals.submit(
                        directory,
                        applicant,
                        request.email,
                        (request.platform, action),
                        Some(&active.target.directory),
                        &current,
                    ) {
                        Ok((Decision::Approved, _)) if apply => {
                            Ok(RegistrationReply::Status(Status::Approved))
                        }
                        Ok((Decision::Approved, template)) => Ok(RegistrationReply::Send(template)),
                        Ok((Decision::Pending, _)) => {
                            Ok(RegistrationReply::Status(Status::PendingApproval))
                        }
                        Ok((Decision::Rejected, _)) if apply => {
                            Ok(RegistrationReply::Status(Status::Rejected))
                        }
                        Ok((Decision::Rejected, _)) => Err("user_registration_rejected"),
                        Err("user_registration_verification_active" | "account_busy") => {
                            Ok(RegistrationReply::Wait)
                        }
                        Err(error) => Err(error),
                    }
                }
                _ => Err("account_unauthorized"),
            }
        })?;
        let template = match reply {
            RegistrationReply::Status(status) => {
                return Ok((protocol::registration_status(flow, status), None));
            }
            RegistrationReply::Wait => {
                self.with(control, |owner| owner.require_current(control))?;
                return Ok((protocol::email_unavailable(flow), None));
            }
            RegistrationReply::Send(template) => template,
        };
        if !mailer.is_configured() {
            return Ok((protocol::mail_not_configured(flow), None));
        }
        let issue = challenges.issue_registration(
            Zeroizing::new(request.email.to_owned()),
            mailer,
            control,
            template.as_ref(),
        );
        self.with(control, |owner| owner.require_current(control))?;
        let challenge = match issue {
            Ok(challenge) => challenge,
            Err(VerificationError::Limited | VerificationError::Mail(MailError::Unavailable)) => {
                return Ok((protocol::email_unavailable(flow), None));
            }
            Err(error) => return Err(error.account_error("user_registration_rejected")),
        };
        match mail_submission(challenge.submission) {
            Ok(submission) => Ok((
                protocol::issued(flow, submission, challenge.expires.min(deadline))?,
                Some(challenge),
            )),
            Err("account_email_not_sent") => Ok((protocol::email_unavailable(flow), None)),
            Err(error) => Err(error),
        }
    }

    pub(super) fn serve_registration(
        &mut self,
        service: &mut Service<'_>,
        challenges: &mut EmailChallenges,
        mailer: &VerificationMailer,
        approvals: &RegistrationApprovals,
        control: &MailControl<'_>,
        mut observe: impl FnMut(&Candidate, PasswordChangePhase) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.with(control, |owner| {
            owner.admit_email(service, protocol::REGISTRATION_SCOPE, control)
        })?;
        let mut flow = Flow::new(control)?;
        let mut pending = None;
        let mut recovery = None;
        respond(
            service,
            control.deadline(),
            None,
            None,
            |bytes, network, client, applicant| {
                let operation = flow.begin(network, client, applicant);
                let request = protocol::Request::parse(bytes)?;
                if request.operation == protocol::Operation::Recover {
                    if !mailer.is_configured() {
                        self.with(&operation, |owner| {
                            owner.admit_mailbox_request(&request, challenges, &operation)
                        })?;
                        return Ok(protocol::mail_not_configured(&flow.id));
                    }
                    let work = self.start_recovery(
                        &request,
                        challenges,
                        mailer,
                        &operation,
                        &flow.control,
                    )?;
                    let reply =
                        protocol::issued(&flow.id, protocol::Submission::Unknown, work.expires())?;
                    recovery = Some(work);
                    return Ok(reply);
                }
                if !matches!(
                    request.operation,
                    protocol::Operation::Register
                        | protocol::Operation::RegistrationApplication
                        | protocol::Operation::RegistrationStatus
                ) {
                    return Err("account_unauthorized");
                }
                let (reply, issued) = self.start_registration(
                    &request,
                    applicant,
                    &flow.id,
                    flow.control.deadline(),
                    (challenges, mailer, approvals),
                    &operation,
                )?;
                pending = issued.map(|issued| (Zeroizing::new(request.email.to_owned()), issued));
                Ok(reply)
            },
        )?;
        let mut committed = false;
        if let Some(pending) = pending {
            flow.control = flow.control.until(pending.1.expires);
            self.finish_registration(
                service,
                &flow,
                (challenges, approvals),
                pending,
                &mut |candidate, phase| {
                    committed = matches!(phase, PasswordChangePhase::Committed);
                    observe(candidate, phase)
                },
            )?;
        }
        if let Some(recovery) = recovery {
            flow.control = flow.control.until(recovery.expires());
            committed = self.finish_recovery(service, &flow, challenges, recovery, &mut observe)?;
        }
        let current = self.with(control, |owner| owner.require_current(control));
        if committed {
            current.map_err(unknown)
        } else {
            current
        }
    }

    pub(super) fn finish_registration(
        &mut self,
        service: &mut Service<'_>,
        flow: &Flow<'_>,
        (challenges, approvals): (&mut EmailChallenges, &RegistrationApprovals),
        (recipient, issued): (Zeroizing<String>, IssuedChallenge),
        observe: &mut impl FnMut(&Candidate, PasswordChangePhase) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let verification = OnceCell::new();
        let public = service.has_scope(protocol::REGISTRATION_SCOPE);
        let ready = wait_for_code(
            service,
            flow,
            protocol::Operation::Register,
            |answer, control| {
                let code = answer.code;
                match approvals.require_mailbox(&recipient) {
                    Ok(()) => (),
                    Err("user_mail_domain_rejected") => {
                        return Ok(CodeAttempt::Rejected(protocol::CodeRejection::Ended));
                    }
                    Err(error) => return Err(error),
                }
                self.with(&control, |owner| owner.require_current(&control))?;
                let error = |e: VerificationError| e.account_error("user_registration_rejected");
                let verified = if public {
                    match challenges
                        .verify_registration_attempt(issued.id, recipient.clone(), code, &control)
                        .map_err(error)?
                    {
                        CodeAttempt::Verified(proof) => proof,
                        CodeAttempt::Rejected(reason) => {
                            self.with(&control, |owner| owner.require_current(&control))?;
                            return Ok(CodeAttempt::Rejected(reason));
                        }
                    }
                } else {
                    challenges
                        .verify(issued.id, recipient.clone(), code, &control)
                        .map_err(error)?
                };
                let password = answer.password.ok_or("peer_account_password_invalid")?;
                let activation = match self.with(&control, |owner| {
                    owner.prepare_registration_with_password(verified, Some(password), &control)
                }) {
                    Ok(activation) => activation,
                    Err("user_directory_duplicate") => {
                        return Ok(CodeAttempt::Rejected(protocol::CodeRejection::MailboxInUse));
                    }
                    Err("user_directory_full") => {
                        return Ok(CodeAttempt::Rejected(protocol::CodeRejection::Ended));
                    }
                    Err(error) => return Err(error),
                };
                verification
                    .set(control)
                    .map_err(|_| "account_email_state")?;
                let value = candidate(activation.candidate.selection());
                Ok(CodeAttempt::Verified((activation, value)))
            },
            observe,
        )?;
        let Some((activation, value)) = ready else {
            return Ok(());
        };
        let control = verification.get().ok_or("account_email_state")?;
        confirm(
            service,
            flow,
            control,
            &value,
            |_, submitted| {
                let account = self.with(control, |owner| {
                    owner.require_current(control)?;
                    // The directory owner remains exclusive. Reuse its directory
                    // lease when the approvals file has the same parent.
                    let lease = owner
                        .active()?
                        .target
                        .directory
                        .try_clone()
                        .map_err(|_| "account_unavailable")?;
                    approvals.with_allowed_mailbox(&recipient, &lease, || {
                        activation.commit(owner, control, &|| Ok(()), || submitted.set(true))
                    })
                })?;
                let mut output = Zeroizing::new(Vec::with_capacity(512));
                account.deliver_credentials(&mut *output)?;
                Ok(output)
            },
            observe,
        )
    }
}
