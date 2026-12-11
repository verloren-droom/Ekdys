//! The original mailbox proofs and directory transactions, on one admitted service.
use super::*;
use crate::accounts::{
    mail::{MailError, VerificationMailer},
    registration::RegistrationApprovals,
    verification::{CodeAttempt, EmailChallenges},
};
use ekdys_peer::{
    ClientAdmission, Service,
    account::{Candidate, email as protocol},
};
use std::{
    cell::{Cell, OnceCell},
    sync::Mutex,
    time::Duration,
};

mod recovery;
mod registration;

struct Flow<'a> {
    id: [u8; 16],
    control: MailControl<'a>,
    client: Option<ClientAdmission>,
    applicant: Option<[u8; 32]>,
}

impl<'a> Flow<'a> {
    fn new(control: &MailControl<'a>) -> Result<Self, &'static str> {
        let mut id = [0; 16];
        SystemRandom::new()
            .fill(&mut id)
            .map_err(|_| "account_random")?;
        if id == [0; 16] {
            return Err("account_random");
        }
        Ok(Self {
            id,
            control: control.until(control.deadline()),
            client: None,
            applicant: None,
        })
    }

    fn begin(
        &mut self,
        network: &Control<'_>,
        client: ClientAdmission,
        applicant: [u8; 32],
    ) -> MailControl<'a> {
        self.client = Some(client);
        self.applicant = Some(applicant);
        self.control = self.control.until(Instant::now() + protocol::LIFETIME);
        self.control.until(network.deadline())
    }
}

/// These refusals cannot commit credentials. A new workflow may follow only
/// after the directory owner has independently rechecked its current state.
pub fn email_workflow_rejected(code: &str) -> bool {
    matches!(
        code,
        "account_email_cancelled"
            | "account_email_expired"
            | "account_email_not_sent"
            | "account_email_reply_lost"
            | "account_unauthorized"
            | "peer_account_protocol"
            | "peer_account_password_invalid"
            | "user_login_rate_limited"
            | "user_registration_rejected"
            | "user_mail_domain_rejected"
            | "user_recovery_rejected"
            | "user_email_change_rejected"
            | "user_directory_confirmation"
            | "user_directory_candidate_stale"
    )
}

fn respond(
    service: &mut Service<'_>,
    deadline: Instant,
    client: Option<ClientAdmission>,
    applicant: Option<[u8; 32]>,
    response: impl FnOnce(
        &[u8],
        &ekdys_peer::Control<'_>,
        ClientAdmission,
        [u8; 32],
    ) -> Result<Zeroizing<Vec<u8>>, &'static str>,
) -> Result<(), &'static str> {
    let registration = service.has_scope(protocol::REGISTRATION_SCOPE);
    let overhead = if registration {
        protocol::REGISTRATION_PROOF_BYTES
    } else {
        0
    };
    let mut response = Some(response);
    let (result, refusal) = loop {
        let mut refusal = None;
        let mut has_response = false;
        let result = service.respond_admitted(
            protocol::MAX_REQUEST + overhead,
            deadline,
            client,
            |bytes, network, client| {
                let (body, owner) = if registration {
                    let (proof, body) = bytes
                        .split_at_checked(overhead)
                        .ok_or("peer_account_protocol")?;
                    if proof == [0; protocol::REGISTRATION_PROOF_BYTES] {
                        return Err("peer_account_protocol");
                    }
                    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
                    digest.update(b"Ekdys registration applicant\0\x01");
                    digest.update(proof);
                    let owner: [u8; 32] = digest.finish().as_ref().try_into().expect("SHA256");
                    if applicant.is_some_and(|expected| expected != owner) {
                        return Err("account_unauthorized");
                    }
                    (body, owner)
                } else {
                    (bytes, client.sha256)
                };
                let result =
                    response.take().expect("single response")(body, network, client, owner);
                has_response = result.is_ok();
                if let Err(code) = result.as_ref()
                    && email_workflow_rejected(code)
                {
                    refusal = Some(*code);
                }
                result
            },
        );
        if registration && response.is_some() && result == Err("peer_exchange_unknown") {
            continue;
        }
        if registration
            && has_response
            && matches!(
                result,
                Err("peer_exchange_unknown" | "peer_conversation_unknown")
            )
        {
            break (Err("account_email_reply_lost"), None);
        }
        break (result, refusal);
    };
    // Transport conservatively calls all dispatched callback failures unknown.
    // Only this domain can prove a specific precommit refusal. Lost replies,
    // commit failures and cleanup failures retain their original unknown state.
    match (result, refusal) {
        (Err("peer_exchange_unknown"), Some(code)) => Err(code),
        (result, _) => result,
    }
}

enum Workflow<'a> {
    Register(&'a mut UserDirectory, Zeroizing<String>),
    Recover(SelfRecovery<'a>),
    Change(EmailChange<'a>),
}
enum Prepared<'a, 'c> {
    Recover(PreparedUserRecovery<'a, 'c>),
    Change(PreparedEmailChange<'a, 'c>),
}
impl Prepared<'_, '_> {
    fn selection(&self) -> &DirectorySelection {
        match self {
            Self::Recover(v) => v.candidate(),
            Self::Change(v) => v.candidate(),
        }
    }
    fn commit(self, confirmed: &[u8]) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let hash = encode_hex(confirmed);
        if hash != self.selection().record_hash() {
            return Err("user_directory_confirmation");
        }
        let mut output = Zeroizing::new(Vec::with_capacity(512));
        match self {
            Self::Recover(v) => {
                v.commit(&hash, &mut *output)?;
            }
            Self::Change(v) => {
                v.commit(&hash, &mut *output)?;
            }
        }
        Ok(output)
    }
}

impl UserDirectory {
    /// One admitted client and source, with a single nonrenewable workflow.
    /// The caller explicitly closes the service on every result.
    pub fn serve_email(
        &mut self,
        service: &mut Service<'_>,
        challenges: &mut EmailChallenges,
        mailer: &VerificationMailer,
        approvals: &RegistrationApprovals,
        control: &MailControl<'_>,
        mut observe: impl FnMut(&Candidate, PasswordChangePhase) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if service.has_scope(protocol::REGISTRATION_SCOPE) {
            return DirectoryAccess::Exclusive(self)
                .serve_registration(service, challenges, mailer, approvals, control, observe);
        }
        self.admit_email(service, protocol::SCOPE, control)?;
        let mut flow = Flow::new(control)?;
        let mut session = None;
        let result = run(
            self,
            &mut session,
            service,
            challenges,
            (mailer, approvals),
            &mut flow,
            &mut observe,
        );
        if let Some(session) = session {
            session.logout();
        }
        result?;
        self.require_current(control).map_err(unknown)
    }

    pub fn serve_shared_registration(
        directory: &Mutex<Self>,
        service: &mut Service<'_>,
        challenges: &mut EmailChallenges,
        mailer: &VerificationMailer,
        approvals: &RegistrationApprovals,
        control: &MailControl<'_>,
        observe: impl FnMut(&Candidate, PasswordChangePhase) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        DirectoryAccess::Shared(directory)
            .serve_registration(service, challenges, mailer, approvals, control, observe)
    }

    fn admit_email(
        &mut self,
        service: &Service<'_>,
        scope: &str,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.require_current(control)?;
        if !service.has_scope(scope)
            || !service.has_source_restriction()
            || self.active()?.current_authority.is_none()
        {
            return Err("account_admission_required");
        }
        Ok(())
    }

    fn admit_mailbox_request(
        &mut self,
        request: &protocol::Request<'_>,
        challenges: &EmailChallenges,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.require_current(control)?;
        let active = self.active()?;
        if parse_hex(request.instance) != Some(active.authority_instance)
            || parse_hex(request.deployment) != Some(active.deployment)
        {
            return Err("account_unauthorized");
        }
        challenges.require_deployment(&active.deployment)?;
        self.login_attempt(control)
    }
}

fn mail_submission(result: Result<(), MailError>) -> Result<protocol::Submission, &'static str> {
    match result {
        Ok(()) => Ok(protocol::Submission::Accepted),
        Err(MailError::DeliveryUnknown) => Ok(protocol::Submission::Unknown),
        Err(MailError::NotSent | MailError::Unavailable) => Err("account_email_not_sent"),
        Err(MailError::Deadline) => Err("account_email_expired"),
        Err(MailError::Cancelled) => Err("account_email_cancelled"),
        Err(MailError::InvalidRecipient | MailError::InvalidCode) => Err("account_email_state"),
    }
}

fn run<'a>(
    owner: &'a mut UserDirectory,
    session: &'a mut Option<UserSession>,
    service: &mut Service<'_>,
    challenges: &mut EmailChallenges,
    (mailer, approvals): (&VerificationMailer, &RegistrationApprovals),
    flow: &mut Flow<'_>,
    observe: &mut impl FnMut(&Candidate, PasswordChangePhase) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let mut issued = None;
    {
        let issued_slot = &mut issued;
        let challenges = &mut *challenges;
        respond(
            service,
            flow.control.deadline(),
            None,
            None,
            |bytes, network, client, applicant| {
                let operation = flow.begin(network, client, applicant);
                let request = protocol::Request::parse(bytes)?;
                let recipient = Zeroizing::new(request.email.to_owned());
                let (work, challenge) = match request.operation {
                    protocol::Operation::Register
                    | protocol::Operation::RegistrationApplication
                    | protocol::Operation::RegistrationStatus => {
                        let (reply, challenge) = DirectoryAccess::Exclusive(&mut *owner)
                            .start_registration(
                                &request,
                                applicant,
                                &flow.id,
                                flow.control.deadline(),
                                (challenges, mailer, approvals),
                                &operation,
                            )?;
                        if let Some(challenge) = challenge {
                            *issued_slot = Some((Workflow::Register(owner, recipient), challenge));
                        }
                        return Ok(reply);
                    }
                    protocol::Operation::Recover => {
                        owner.admit_mailbox_request(&request, challenges, &operation)?;
                        let mut work = owner.prepare_self_recovery(recipient, &operation)?;
                        let challenge = work.issue(challenges, mailer, &operation)?;
                        (Workflow::Recover(work), challenge)
                    }
                    protocol::Operation::ChangeEmail => {
                        owner.admit_mailbox_request(&request, challenges, &operation)?;
                        let password = request.password.ok_or("account_unauthorized")?;
                        *session = Some(owner.login(
                            request.user.ok_or("account_unauthorized")?,
                            password,
                            Instant::now(),
                            &operation,
                        )?);
                        let mut work = owner.prepare_email_change(
                            session.as_mut().expect("authenticated session"),
                            password,
                            recipient,
                            &operation,
                        )?;
                        let challenge = work.issue(challenges, mailer, &operation)?;
                        (Workflow::Change(work), challenge)
                    }
                };
                let status = mail_submission(challenge.submission)?;
                let reply = protocol::issued(
                    &flow.id,
                    status,
                    challenge.expires.min(flow.control.deadline()),
                )?;
                *issued_slot = Some((work, challenge));
                Ok(reply)
            },
        )?;
    }
    let Some((workflow, issued)) = issued else {
        return Ok(());
    };
    let verification = OnceCell::new();
    flow.control = flow.control.until(issued.expires);
    match workflow {
        Workflow::Register(owner, recipient) => DirectoryAccess::Exclusive(owner)
            .finish_registration(
                service,
                flow,
                (challenges, approvals),
                (recipient, issued),
                observe,
            ),
        Workflow::Recover(mut work) => finish(
            service,
            flow,
            &verification,
            protocol::Operation::Recover,
            single_attempt(&verification, |code, control| {
                work.verify(challenges, (issued.id, code), control)
                    .map(Prepared::Recover)
            }),
            observe,
        ),
        Workflow::Change(work) => finish(
            service,
            flow,
            &verification,
            protocol::Operation::ChangeEmail,
            single_attempt(&verification, |code, control| {
                work.verify(challenges, (issued.id, code), control)
                    .map(Prepared::Change)
            }),
            observe,
        ),
    }
}

fn single_attempt<'a, 'c>(
    verification: &'c OnceCell<MailControl<'c>>,
    prepare: impl FnOnce(
        Zeroizing<String>,
        &'c MailControl<'c>,
    ) -> Result<Prepared<'a, 'c>, &'static str>,
) -> impl FnMut(Zeroizing<String>, MailControl<'c>) -> Result<CodeAttempt<Prepared<'a, 'c>>, &'static str>
{
    let mut prepare = Some(prepare);
    move |code, control| {
        let control = verification.get_or_init(|| control);
        prepare.take().ok_or("account_email_state")?(code, control).map(CodeAttempt::Verified)
    }
}

fn waiting_error(error: &'static str, deadline: std::time::Instant) -> &'static str {
    if error == "peer_deadline_exceeded" && Instant::now() >= deadline {
        "account_email_expired"
    } else {
        error
    }
}

fn finish<'a, 'c>(
    service: &mut Service<'_>,
    flow: &'c Flow<'c>,
    verification: &'c OnceCell<MailControl<'c>>,
    operation: protocol::Operation,
    mut prepare: impl FnMut(
        Zeroizing<String>,
        MailControl<'c>,
    ) -> Result<CodeAttempt<Prepared<'a, 'c>>, &'static str>,
    observe: &mut impl FnMut(&Candidate, PasswordChangePhase) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let ready = wait_for_code(
        service,
        flow,
        operation,
        |answer, control| {
            Ok(match prepare(answer.code, control)? {
                CodeAttempt::Verified(prepared) => {
                    let value = candidate(prepared.selection());
                    CodeAttempt::Verified((prepared, value))
                }
                CodeAttempt::Rejected(reason) => CodeAttempt::Rejected(reason),
            })
        },
        observe,
    )?;
    let Some((prepared, value)) = ready else {
        return Ok(());
    };
    let control = verification.get().ok_or("account_email_state")?;
    confirm(
        service,
        flow,
        control,
        &value,
        |hash, submitted| {
            submitted.set(true);
            prepared.commit(hash)
        },
        observe,
    )
}

fn candidate(selection: &DirectorySelection) -> Candidate {
    Candidate {
        hash: parse_hex(selection.record_hash()).expect("own digest"),
        revision: selection.revision(),
    }
}

type CheckedCode<T> = CodeAttempt<(T, Candidate)>;

fn wait_for_code<'c, T>(
    service: &mut Service<'_>,
    flow: &'c Flow<'c>,
    operation: protocol::Operation,
    mut prepare: impl FnMut(
        protocol::CodeAnswer,
        MailControl<'c>,
    ) -> Result<CheckedCode<T>, &'static str>,
    observe: &mut impl FnMut(&Candidate, PasswordChangePhase) -> Result<(), &'static str>,
) -> Result<Option<(T, Candidate)>, &'static str> {
    let mut prepared = None;
    let aborted = Cell::new(false);
    let code_deadline = flow.control.deadline();
    let format = operation.code_format();
    let requires_password = operation == protocol::Operation::Register;
    let accepts_password = requires_password
        || (operation == protocol::Operation::Recover
            && service.has_scope(protocol::REGISTRATION_SCOPE));
    loop {
        let mut rejection = None;
        respond(
            service,
            code_deadline,
            flow.client,
            flow.applicant,
            |bytes, network, _, _| {
                if protocol::step(bytes, &flow.id, 0, 0).is_ok() {
                    aborted.set(true);
                    return Ok(Zeroizing::new(vec![0]));
                }
                let extra = bytes.len().saturating_sub(17 + format.bytes());
                if extra > ekdys_peer::account::password::MAX_USER_PASSWORD_BYTES
                    || (extra > 0 && !accepts_password)
                    || (extra == 0 && requires_password)
                {
                    return Err("peer_account_protocol");
                }
                let body = protocol::step(bytes, &flow.id, 2, format.bytes() + extra)?;
                let (code, chosen) = body.split_at(format.bytes());
                if !format.valid(code) {
                    return Err("peer_account_protocol");
                }
                let secret = |bytes| {
                    std::str::from_utf8(bytes)
                        .map(|text| Zeroizing::new(text.to_owned()))
                        .map_err(|_| "peer_account_protocol")
                };
                let control = flow.control.until(
                    network
                        .deadline()
                        .min(Instant::now() + Duration::from_secs(15)),
                );
                let result = prepare(
                    protocol::CodeAnswer {
                        code: secret(code)?,
                        password: (extra > 0)
                            .then(|| {
                                ekdys_peer::account::password::user_password(
                                    std::str::from_utf8(chosen)
                                        .map_err(|_| "peer_account_password_invalid")?,
                                )
                            })
                            .transpose()?,
                    },
                    control,
                )?;
                let (activation, value) = match result {
                    CodeAttempt::Verified(prepared) => prepared,
                    CodeAttempt::Rejected(reason) => {
                        rejection = Some(reason);
                        return Ok(reason.reply(&flow.id));
                    }
                };
                observe(&value, PasswordChangePhase::Prepared)?;
                let reply = Zeroizing::new(value.bytes()?);
                prepared = Some((activation, value));
                Ok(reply)
            },
        )
        .map_err(|error| waiting_error(error, code_deadline))?;
        match rejection {
            Some(protocol::CodeRejection::Retry) => continue,
            Some(protocol::CodeRejection::Ended | protocol::CodeRejection::MailboxInUse) => {
                return Ok(None);
            }
            None => break,
        }
    }
    if aborted.get() {
        return Err("account_email_cancelled");
    }
    prepared.map(Some).ok_or("account_email_state")
}

fn confirm(
    service: &mut Service<'_>,
    flow: &Flow<'_>,
    control: &MailControl<'_>,
    value: &Candidate,
    commit: impl FnOnce(&[u8], &Cell<bool>) -> Result<Zeroizing<Vec<u8>>, &'static str>,
    observe: &mut impl FnMut(&Candidate, PasswordChangePhase) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let aborted = Cell::new(false);
    let submitted = Cell::new(false);
    let deadline = control.deadline();
    respond(
        service,
        deadline,
        flow.client,
        flow.applicant,
        |bytes, network, _, _| {
            if protocol::step(bytes, &flow.id, 0, 0).is_ok() {
                aborted.set(true);
                return Ok(Zeroizing::new(vec![0]));
            }
            let hash = protocol::step(bytes, &flow.id, 3, 32)?;
            if hash != value.hash {
                return Err("user_directory_confirmation");
            }
            network.check_release()?;
            check(control)?;
            let output = commit(hash, &submitted)?;
            observe(value, PasswordChangePhase::Committed)?;
            check(control)?;
            Ok(output)
        },
    )
    .and_then(|()| {
        if aborted.get() {
            Err("account_email_cancelled")
        } else {
            Ok(())
        }
    })
    .map_err(|error| {
        if submitted.get() && error != "account_email_reply_lost" {
            unknown(error)
        } else {
            waiting_error(error, deadline)
        }
    })
}

fn unknown(error: &'static str) -> &'static str {
    if error.contains("cleanup_failed") {
        "account_email_unknown_cleanup_failed"
    } else {
        "account_email_unknown"
    }
}
