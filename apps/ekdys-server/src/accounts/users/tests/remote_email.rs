use super::*;
use crate::{
    accounts::registration::RegistrationApprovals, current::Authority, test_support::peer_pki::Pki,
};
use ekdys_peer::{
    Control, Listener, PasswordClient, PasswordServer, Reference, Revocations, Service,
    account::{
        email as protocol,
        registration::{Change, MailTemplate, Platform, Status},
    },
};

const CHOSEN_REGISTRATION_PASSWORD: &str = "自选密码-Peer42!";

fn registration_answer(code: Zeroizing<String>) -> protocol::CodeAnswer {
    protocol::CodeAnswer {
        code,
        password: Some(secret(CHOSEN_REGISTRATION_PASSWORD)),
    }
}

fn canonical_registration_password() -> Zeroizing<String> {
    ekdys_peer::account::password::user_password(CHOSEN_REGISTRATION_PASSWORD).unwrap()
}

fn approvals(directory: &Directory, required: bool) -> RegistrationApprovals {
    let key = || Zeroizing::new([31; 32]);
    RegistrationApprovals::initialize(&directory.path(), DEPLOYMENT, key()).unwrap();
    let approvals = RegistrationApprovals::open(&directory.path(), DEPLOYMENT, key()).unwrap();
    if !required {
        approvals
            .change(Change::Require { required: false }, &|| Ok(()))
            .unwrap();
    }
    approvals
}

fn password_transport(pki: &Pki) -> PasswordServer {
    let chain = pki.chain(1);
    let key = pki.key(1);
    let mut material = Zeroizing::new(vec![127, 0, 0, 1]);
    for bytes in [chain, &key] {
        material.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    }
    material.extend_from_slice(chain);
    material.extend_from_slice(&key);
    PasswordServer::read_local(&mut material.as_slice()).unwrap()
}

#[test]
fn registration_waits_for_approval_before_sending_mail() {
    registration_approval(false, false);
}

#[test]
fn registration_without_client_certificate_preserves_approval_and_mailbox_proof() {
    registration_approval(true, false);
}

#[test]
fn registration_exhausts_the_original_code_without_creating_an_account() {
    registration_approval(true, true);
}

fn registration_approval(server_only: bool, exhaust: bool) {
    let pki = Pki::new();
    let directory = Directory::new();
    let state = Directory::new();
    let approval_directory = Directory::new();
    let approvals = approvals(&approval_directory, true);
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let shared = Arc::new(Mutex::new(directory.init(&control)));
    let selection = shared.lock().unwrap().current_selection(&control).unwrap();
    let instance = encode_hex(&selection.instance);
    let mut authority = Authority::initialize(
        &state.path(),
        selection,
        Zeroizing::new([0x58; 32]),
        &|| Ok(()),
    )
    .unwrap();
    current::serve_mailbox(&mut authority, &pki, |client| {
        shared
            .lock()
            .unwrap()
            .bind_current_authority(client, &control)
            .unwrap();
        let directory = shared.as_ref();
        let accounts = ApplicationAccounts::new(shared.clone(), true);
        assert!(accounts.registered_accounts());
        assert!(accounts.enabled(&|| Ok(())).unwrap().is_empty());
        let busy = directory.lock().unwrap();
        assert_eq!(accounts.enabled(&|| Ok(())), Err("user_directory_busy"));
        drop(busy);
        let listener = Listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            &Control::new(Instant::now(), &|| false),
        )
        .unwrap();
        let address = listener.local_addr().unwrap();
        let mut service = if server_only {
            Service::supervised_registration(
                listener,
                password_transport(&pki),
                control.deadline(),
                &|| false,
                Service::MAX_ACCEPTED,
            )
            .unwrap()
        } else {
            Service::supervised(
                listener,
                pki.pair(1, 0, protocol::SCOPE),
                control.deadline(),
                &|| false,
            )
            .unwrap()
            .restrict_source(std::net::Ipv4Addr::LOCALHOST)
            .unwrap()
        };
        let code = Arc::new(Mutex::new(secret("")));
        let mailer = VerificationMailer::with_transport(Capture {
            code: code.clone(),
            unknown: false,
        });
        let mut challenges = EmailChallenges::new(DEPLOYMENT).unwrap();
        let connector = pki
            .pair(0, 1, protocol::SCOPE)
            .connector(
                Reference::new(&pki.pin(1), protocol::SCOPE).unwrap(),
                address,
                "peer.ekdys.test",
            )
            .unwrap();
        let mailbox = "pending@example.test";
        let password = PasswordClient::registration(
            &pki.pin(1),
            &pki.root,
            Revocations::new(&crate::test_support::peer_pki::hash(&pki.crls), &pki.crls).unwrap(),
        )
        .unwrap();
        let mut exchange = |mailbox, operation, sends_code: bool, proof: u8| {
            let request = protocol::Request {
                version: 1,
                operation,
                instance: &instance,
                deployment: DEPLOYMENT,
                email: mailbox,
                user: None,
                password: None,
                platform: matches!(
                    operation,
                    protocol::Operation::Register | protocol::Operation::RegistrationApplication
                )
                .then_some(Platform::Macos),
            };
            // Reopen the encrypted approval store between requests.
            let reopened = RegistrationApprovals::open(
                &approval_directory.path(),
                DEPLOYMENT,
                Zeroizing::new([31; 32]),
            )
            .unwrap();
            std::thread::scope(|threads| {
                let client = threads.spawn(|| {
                    let mut attempts = 0;
                    protocol::execute_with(
                        &request,
                        control.deadline(),
                        &|| Ok(()),
                        |prompt| {
                            assert!(sends_code);
                            if server_only {
                                directory.try_lock().unwrap().current_selection(&control).unwrap();
                            }
                            assert_eq!(
                                matches!(prompt, protocol::CodePrompt::Retry),
                                attempts > 0,
                            );
                            let code = code.lock().unwrap().clone();
                            assert_eq!(code.len(), 8);
                            attempts += 1;
                            if server_only && (exhaust || attempts == 1) {
                                let suffix = if code.ends_with('0') { "1" } else { "0" };
                                Ok(registration_answer(secret(&format!("{}{suffix}", &code[..7]))))
                            } else {
                                Ok(registration_answer(code))
                            }
                        },
                        |candidate| {
                            if server_only {
                                directory.try_lock().unwrap().current_selection(&control).unwrap();
                            }
                            Ok(candidate.hash)
                        },
                        &protocol::Confirmation::default(),
                        |body, control| {
                            if server_only {
                                let mut frame =
                                    Zeroizing::new(vec![proof; protocol::REGISTRATION_PROOF_BYTES]);
                                frame.extend_from_slice(body);
                                password.converse(address, "peer.ekdys.test", control, |peer| {
                                    peer.send(&frame)?;
                                    peer.receive()
                                })
                            } else {
                                connector.query(body, control)
                            }
                        },
                    )
                    .inspect(|_| {
                        assert_eq!(attempts, if !sends_code {
                            0
                        } else if exhaust {
                            protocol::MAX_CODE_ATTEMPTS
                        } else if server_only {
                            2
                        } else {
                            1
                        });
                    }).unwrap()
                });
                let mut committed = false;
                let observe = |_: &ekdys_peer::account::Candidate, phase| {
                    assert!(sends_code && !exhaust);
                    committed |= matches!(phase, PasswordChangePhase::Committed);
                    Ok(())
                };
                if server_only {
                    UserDirectory::serve_shared_registration(
                        directory,
                        &mut service,
                        &mut challenges,
                        &mailer,
                        &reopened,
                        &control,
                        observe,
                    )
                } else {
                    directory.lock().unwrap().serve_email(
                        &mut service,
                        &mut challenges,
                        &mailer,
                        &reopened,
                        &control,
                        observe,
                    )
                }
                .unwrap();
                assert_eq!(committed, sends_code && !exhaust);
                client.join().unwrap()
            })
        };
        let register = protocol::Operation::Register;
        let apply = protocol::Operation::RegistrationApplication;
        let status = protocol::Operation::RegistrationStatus;
        if !server_only {
            assert!(matches!(
                exchange(mailbox, status, false, 1),
                protocol::Receipt::Registration(Status::NotSubmitted)
            ));
        }
        let pending = [apply, register, status];
        // Leave one of the original eight budget slots for the first login.
        let pending = if server_only && !exhaust {
            &pending[..2]
        } else {
            &pending[..]
        };
        for (index, &operation) in pending.iter().enumerate() {
            if server_only && index == 0 {
                // Model the administrator holding the approvals write lease.
                let lease =
                    std::fs::File::open(approval_directory.path().parent().unwrap()).unwrap();
                lease.try_lock().unwrap();
                assert!(matches!(
                    exchange(mailbox, if exhaust { status } else { register }, false, 1),
                    protocol::Receipt::EmailUnavailable
                ));
                lease.unlock().unwrap();
                assert!(code.lock().unwrap().is_empty());
                continue;
            }
            assert!(matches!(
                exchange(mailbox, operation, false, 1),
                protocol::Receipt::Registration(Status::PendingApproval)
            ));
            assert!(code.lock().unwrap().is_empty());
        }
        let list = approvals
            .change(Change::List { after: None }, &|| Ok(()))
            .unwrap();
        let pending = list["applications"].as_array().unwrap();
        assert_eq!(list["required"], true);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0]["mailbox"], mailbox);
        assert_eq!(pending[0]["platform"], "macos");
        approvals
            .change(
                Change::Decide {
                    id: pending[0]["id"].as_str().unwrap().into(),
                    approved: true,
                },
                &|| Ok(()),
            )
            .unwrap();
        assert!(matches!(
            exchange(mailbox, status, false, 1),
            protocol::Receipt::Registration(Status::Approved)
        ));
        assert!(code.lock().unwrap().is_empty());
        if !server_only {
            assert!(matches!(
                exchange(mailbox, apply, false, 1),
                protocol::Receipt::Registration(Status::Approved)
            ));
            assert!(code.lock().unwrap().is_empty());
        }
        if server_only {
            assert!(matches!(
                exchange(mailbox, status, false, 2),
                protocol::Receipt::Registration(Status::NotSubmitted)
            ));
        }
        approvals
            .change(
                Change::SetMailTemplate {
                    revision: 0,
                    template: Some(MailTemplate {
                        subject: "Welcome to the test server".into(),
                        body: "Registration approved\nUse {{code}} to continue.".into(),
                    }),
                },
                &|| Ok(()),
            )
            .unwrap();
        if server_only && !exhaust {
            approvals
                .change(Change::Require { required: false }, &|| Ok(()))
                .unwrap();
            let unavailable = "unavailable@example.test";
            for _ in 0..2 {
                assert!(matches!(
                    exchange(unavailable, register, false, 2),
                    protocol::Receipt::EmailUnavailable
                ));
                assert!(code.lock().unwrap().is_empty());
            }
        }
        let receipt = exchange(mailbox, register, true, 1);
        if exhaust {
            assert!(matches!(receipt, protocol::Receipt::VerificationEnded));
            assert!(accounts.enabled(&|| Ok(())).unwrap().is_empty());
        } else {
            let mut credentials = Zeroizing::new(Vec::new());
            receipt.deliver(&mut *credentials).unwrap();
            let credentials: serde_json::Value = serde_json::from_slice(&credentials).unwrap();
            let id = credentials["id"].as_str().unwrap();
            assert!(credentials.get("password").is_none());
            assert_eq!(accounts.enabled(&|| Ok(())).unwrap(), [id]);
            let mut reply = secret(&serde_json::json!({ "accountNameRefs": [id] }).to_string());
            assert!(
                accounts
                    .project_profiles(&mut reply, "", &|| Ok(()))
                    .unwrap()
            );
            let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
            assert!(reply.get("accountNameRefs").is_none());
            assert_eq!(reply["accountNames"][id], format!("User-{}", &id[5..13]));
            directory
                .lock()
                .unwrap()
                .login(
                    id,
                    &canonical_registration_password(),
                    Instant::now(),
                    &control,
                )
                .unwrap()
                .logout();
        }
        service.close().unwrap();
    });
    shared.lock().unwrap().retire().unwrap();
    let accounts = ApplicationAccounts::new(shared, true);
    assert_eq!(
        accounts.enabled(&|| Ok(())),
        Err("user_directory_unavailable")
    );
    authority.close().unwrap();
}

#[test]
fn a_different_socket_source_cannot_reach_tls_or_the_domain_callback() {
    let pki = Pki::new();
    for allowed in [false, true] {
        let network = Control::new(Instant::now(), &|| false);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let address = listener.local_addr().unwrap();
        let source = if allowed { "127.0.0.1" } else { "192.0.2.1" };
        let mut service = Service::supervised(
            listener,
            pki.pair(1, 0, protocol::SCOPE),
            Instant::now() + Duration::from_millis(500),
            &|| false,
        )
        .unwrap()
        .restrict_source(source.parse().unwrap())
        .unwrap();
        std::thread::scope(|threads| {
            let client = threads.spawn(|| {
                pki.pair(0, 1, protocol::SCOPE).connect(
                    address,
                    "peer.ekdys.test",
                    b"test",
                    &Control::new(Instant::now(), &|| false),
                )
            });
            let result = service.respond_next(32, |body, _| {
                assert!(allowed);
                assert_eq!(body, b"test");
                Ok(Zeroizing::new(b"accepted".to_vec()))
            });
            let received = client.join().unwrap();
            assert_eq!(result.is_ok(), allowed);
            assert_eq!(received.is_ok(), allowed);
        });
        assert_eq!(service.stats().accepted, 1);
        assert_eq!(service.stats().dispatched, usize::from(allowed));
        if !allowed {
            assert_eq!(service.stats().pending_peak, 0);
        }
        service.close().unwrap();
    }
}

struct Capture {
    code: Arc<Mutex<Zeroizing<String>>>,
    unknown: bool,
}
impl MailTransport for Capture {
    fn challenge_limits(
        &self,
    ) -> Result<crate::accounts::mail::configuration::MailLimits, &'static str> {
        Ok(Default::default())
    }
    fn verification_mailbox(
        &self,
        _: &[u8; 32],
        _: &str,
        _: &MailControl<'_>,
    ) -> Result<Zeroizing<[u8; 32]>, &'static str> {
        Ok(Zeroizing::new([1; 32]))
    }
    fn reserve_verification(
        &self,
        _: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        control.check().map_err(|_| "synthetic_control")
    }
    fn submit(&self, message: MailMessage<'_>, _: &MailControl<'_>) -> Result<(), SubmissionError> {
        if message.recipient() == "unavailable@example.test" {
            return Err(SubmissionError::NotSubmitted);
        }
        let text = if message.recipient() == "pending@example.test" {
            assert_eq!(message.subject(), "Welcome to the test server");
            message
                .text()
                .strip_prefix("Registration approved\nUse ")
                .unwrap()
                .strip_suffix(" to continue.")
                .unwrap()
        } else {
            message
                .text()
                .split_once('：')
                .unwrap()
                .1
                .split_once('\n')
                .unwrap()
                .0
        };
        *self.code.lock().unwrap() = secret(text);
        if self.unknown {
            Err(SubmissionError::Unknown)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy)]
enum Fault {
    None,
    Code,
    CancelCode,
    Confirmation,
    LostReceipt,
    CancelBeforeCommit,
    Duplicate,
}

fn journey(operation: protocol::Operation, fault: Fault, unknown_mail: bool) {
    let pki = Pki::new();
    let directory = Directory::new();
    let state_directory = Directory::new();
    let approval_directory = Directory::new();
    let approvals = approvals(&approval_directory, false);
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = directory.init(&control);
    let original =
        if operation == protocol::Operation::Register && !matches!(fault, Fault::Duplicate) {
            None
        } else {
            Some(activate(
                &mut owner,
                &mut Mail::new(),
                "email@example.test",
                &control,
            ))
        };
    let mut old = original
        .as_ref()
        .map(|(id, password)| owner.login(id, password, Instant::now(), &control).unwrap());
    let selected = owner.current_selection(&control).unwrap();
    let mut authority = Authority::initialize(
        &state_directory.path(),
        selected,
        Zeroizing::new([0x58; 32]),
        &|| Ok(()),
    )
    .unwrap();
    let prior = fs::read(directory.path()).unwrap();
    current::serve_mailbox(&mut authority, &pki, |client| {
        owner.bind_current_authority(client, &control).unwrap();
        let network = Control::new(Instant::now(), &|| false);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let address = listener.local_addr().unwrap();
        let mut service = Service::supervised(
            listener,
            pki.pair(1, 0, protocol::SCOPE),
            control.deadline(),
            &|| false,
        )
        .unwrap()
        .restrict_source(std::net::Ipv4Addr::LOCALHOST)
        .unwrap();
        let code = Arc::new(Mutex::new(secret("")));
        let mailer = VerificationMailer::with_transport(Capture {
            code: code.clone(),
            unknown: unknown_mail,
        });
        let mut challenges = EmailChallenges::new(DEPLOYMENT).unwrap();
        let request = protocol::Request {
            version: 1,
            operation,
            instance: &encode_hex(&selected.instance),
            deployment: DEPLOYMENT,
            platform: None,
            email: if operation == protocol::Operation::ChangeEmail {
                "new@example.test"
            } else {
                "email@example.test"
            },
            user: if operation == protocol::Operation::ChangeEmail {
                Some(&original.as_ref().unwrap().0)
            } else {
                None
            },
            password: if operation == protocol::Operation::ChangeEmail {
                Some(&original.as_ref().unwrap().1)
            } else {
                None
            },
        };
        let mut candidate = None;
        let (server, client) = std::thread::scope(|threads| {
            let task = threads.spawn(|| {
                let pairing = pki.pair(0, 1, protocol::SCOPE);
                let connector = pairing
                    .connector(
                        Reference::new(&pki.pin(1), protocol::SCOPE).unwrap(),
                        address,
                        "peer.ekdys.test",
                    )
                    .unwrap();
                let confirmation = protocol::Confirmation::default();
                let result = protocol::execute(
                    &connector,
                    &request,
                    control.deadline(),
                    &|| Ok(()),
                    |status| {
                        assert!(matches!(
                            (status, unknown_mail),
                            (
                                protocol::CodePrompt::Initial(
                                    protocol::Submission::Unknown,
                                    1..=300_000
                                ),
                                true
                            ) | (
                                protocol::CodePrompt::Initial(
                                    protocol::Submission::Accepted,
                                    1..=300_000
                                ),
                                false
                            )
                        ));
                        if matches!(fault, Fault::CancelCode) {
                            return Err("synthetic_user_cancelled");
                        }
                        let entered = if matches!(fault, Fault::Code) {
                            let original = code.lock().unwrap();
                            let mut bad = original.clone();
                            let (first, second) = match operation.code_format() {
                                protocol::CodeFormat::Decimal => ("0", "1"),
                                protocol::CodeFormat::Recovery => ("A", "B"),
                            };
                            bad.replace_range(
                                ..1,
                                if &original[..1] == first {
                                    second
                                } else {
                                    first
                                },
                            );
                            bad
                        } else {
                            code.lock().unwrap().clone()
                        };
                        if operation == protocol::Operation::Register {
                            Ok(registration_answer(entered))
                        } else {
                            Ok(entered.into())
                        }
                    },
                    |value| {
                        if matches!(fault, Fault::Confirmation) {
                            Ok([0; 32])
                        } else {
                            Ok(value.hash)
                        }
                    },
                    &confirmation,
                );
                confirmation.result(result)
            });
            let result = owner.serve_email(
                &mut service,
                &mut challenges,
                &mailer,
                &approvals,
                &control,
                |value, phase| {
                    candidate = Some(value.clone());
                    if matches!(phase, PasswordChangePhase::Prepared)
                        && matches!(fault, Fault::CancelBeforeCommit)
                    {
                        cancelled.store(true, Ordering::Release);
                    }
                    if matches!(phase, PasswordChangePhase::Committed)
                        && matches!(fault, Fault::LostReceipt)
                    {
                        Err("synthetic_lost_receipt")
                    } else {
                        Ok(())
                    }
                },
            );
            service.close().unwrap();
            (result, task.join().unwrap())
        });
        match fault {
            Fault::None => {
                assert_eq!(server, Ok(()));
                let receipt = client.unwrap_or_else(|error| panic!("email client: {error}"));
                let mut output = Zeroizing::new(Vec::new());
                receipt.deliver(&mut *output).unwrap();
                let value: serde_json::Value = serde_json::from_slice(&output).unwrap();
                assert_eq!(value["role"], "user");
                if let Some((id, _)) = &original {
                    assert_eq!(value["id"], *id);
                }
                if let Some(session) = &mut old {
                    assert!(
                        owner
                            .with_session(session, &control, |_, current| current())
                            .is_err()
                    );
                }
                let chosen = canonical_registration_password();
                let password = if operation == protocol::Operation::Register {
                    assert!(value.get("password").is_none());
                    chosen.as_str()
                } else {
                    value["password"].as_str().unwrap()
                };
                owner
                    .login(
                        value["id"].as_str().unwrap(),
                        password,
                        Instant::now(),
                        &control,
                    )
                    .unwrap()
                    .logout();
                assert_eq!(service.stats().dispatched, 3);
                assert_ne!(fs::read(directory.path()).unwrap(), prior);
            }
            Fault::LostReceipt => {
                assert_eq!(server, Err("account_email_unknown"));
                assert_eq!(client.err(), Some("peer_account_email_unknown"));
                assert_ne!(fs::read(directory.path()).unwrap(), prior);
                assert_eq!(
                    owner.selection().unwrap().record_hash(),
                    encode_hex(&candidate.unwrap().hash)
                );
            }
            Fault::Duplicate => {
                assert_eq!(server, Ok(()));
                assert!(matches!(client, Ok(protocol::Receipt::MailboxInUse)));
                assert!(candidate.is_none());
                assert_eq!(fs::read(directory.path()).unwrap(), prior);
                owner.current_selection(&control).unwrap();
            }
            Fault::Confirmation | Fault::CancelCode => {
                assert_eq!(server, Err("account_email_cancelled"));
                assert_eq!(
                    client.err(),
                    Some(if matches!(fault, Fault::Confirmation) {
                        "peer_account_email_confirmation"
                    } else {
                        "synthetic_user_cancelled"
                    })
                );
                assert_eq!(
                    service.stats().dispatched,
                    if matches!(fault, Fault::Confirmation) {
                        3
                    } else {
                        2
                    }
                );
                assert_eq!(fs::read(directory.path()).unwrap(), prior);
            }
            _ => {
                assert!(server.is_err());
                assert!(client.is_err());
                assert_eq!(fs::read(directory.path()).unwrap(), prior);
            }
        }
    });
    owner.close().unwrap();
    authority.close().unwrap();
}
#[test]
fn registration_reports_an_existing_mailbox_only_after_verification() {
    journey(protocol::Operation::Register, Fault::Duplicate, false);
}

#[test]
fn admitted_registration_recovery_and_email_change_share_authority_and_revoke_old_sessions() {
    for operation in [
        protocol::Operation::Register,
        protocol::Operation::Recover,
        protocol::Operation::ChangeEmail,
    ] {
        journey(operation, Fault::None, false);
    }
}
#[test]
fn unknown_mail_submission_uses_the_same_challenge_without_resending() {
    journey(protocol::Operation::Recover, Fault::None, true);
}
#[test]
fn unconfirmed_email_changes_never_publish() {
    for fault in [
        Fault::Code,
        Fault::CancelCode,
        Fault::Confirmation,
        Fault::CancelBeforeCommit,
    ] {
        journey(protocol::Operation::ChangeEmail, fault, false);
    }
}
#[test]
fn lost_email_receipt_preserves_unknown_and_the_committed_current_selection() {
    journey(protocol::Operation::Recover, Fault::LostReceipt, false);
}

#[test]
fn public_mailbox_routes_require_independent_current_and_exact_source() {
    let approval_directory = Directory::new();
    let approvals = approvals(&approval_directory, true);
    let pki = Pki::new();
    let directory = Directory::new();
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = directory.init(&control);
    let network = Control::new(Instant::now(), &|| false);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let mut service = Service::new(listener, pki.pair(1, 0, protocol::SCOPE), &network);
    let mut mail = Mail::new();
    assert_eq!(
        owner.serve_email(
            &mut service,
            &mut mail.owner,
            &mail.mailer,
            &approvals,
            &control,
            |_, _| Ok(())
        ),
        Err("account_admission_required")
    );
    let mut service = service
        .restrict_source(std::net::Ipv4Addr::LOCALHOST)
        .unwrap();
    assert_eq!(
        owner.serve_email(
            &mut service,
            &mut mail.owner,
            &mail.mailer,
            &approvals,
            &control,
            |_, _| Ok(())
        ),
        Err("account_admission_required")
    );
    assert_eq!(service.stats().accepted, 0);
    service.close().unwrap();
    owner.close().unwrap();
}

#[test]
fn multiple_admitted_clients_keep_workflows_separate_and_reuse_the_current_directory() {
    use ekdys_peer::ClientAdmission;
    let pki = Pki::new();
    let directory = Directory::new();
    let state = Directory::new();
    let approval_directory = Directory::new();
    let approvals = approvals(&approval_directory, false);
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = directory.init(&control);
    let selected = owner.current_selection(&control).unwrap();
    let mut authority =
        Authority::initialize(&state.path(), selected, Zeroizing::new([0x63; 32]), &|| {
            Ok(())
        })
        .unwrap();
    current::serve_mailbox(&mut authority, &pki, |client| {
        owner.bind_current_authority(client, &control).unwrap();
        let network = Control::new(Instant::now(), &|| false);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let address = listener.local_addr().unwrap();
        let clients: Vec<_> = [0, 2]
            .into_iter()
            .map(|n| {
                ClientAdmission::new(
                    std::net::Ipv4Addr::LOCALHOST,
                    parse_hex(&pki.pin(n)).unwrap(),
                )
                .unwrap()
            })
            .collect();
        let mut service = Service::supervised(
            listener,
            pki.pair(1, 0, protocol::SCOPE),
            control.deadline(),
            &|| false,
        )
        .unwrap()
        .admit_clients(clients)
        .unwrap();
        let code = Arc::new(Mutex::new(secret("")));
        let mailer = VerificationMailer::with_transport(Capture {
            code: code.clone(),
            unknown: false,
        });
        let mut challenges = EmailChallenges::new(DEPLOYMENT).unwrap();
        let (expired, wait_for_expiry) = std::sync::mpsc::channel();
        let pki = &pki;
        let instance = encode_hex(&selected.instance);
        let deadline = control.deadline();
        let original = owner.selection().unwrap();
        let receipts = std::thread::scope(|threads| {
            let task = threads.spawn(move || {
                let connector = |n| {
                    pki.pair(n, 1, protocol::SCOPE)
                        .connector(
                            Reference::new(&pki.pin(1), protocol::SCOPE).unwrap(),
                            address,
                            "peer.ekdys.test",
                        )
                        .unwrap()
                };
                let mut receipts = Vec::new();
                for (index, n) in [0, 0, 2].into_iter().enumerate() {
                    let mailbox = format!("multi{index}@example.test");
                    let request = protocol::Request {
                        version: 1,
                        operation: protocol::Operation::Register,
                        instance: &instance,
                        deployment: DEPLOYMENT,
                        email: &mailbox,
                        user: None,
                        password: None,
                        platform: None,
                    };
                    let confirmation = protocol::Confirmation::default();
                    let abandoned = std::cell::Cell::new(false);
                    let receipt = protocol::execute(
                        &connector(n),
                        &request,
                        deadline,
                        &|| {
                            if abandoned.get() {
                                Err("synthetic_client_disconnected")
                            } else {
                                Ok(())
                            }
                        },
                        |_| {
                            if index == 1 {
                                // Even an otherwise admitted certificate cannot enter another
                                // client's verification step or consume its callback.
                                let rejected = connector(2).query(
                                    b"foreign workflow",
                                    &Control::new(Instant::now(), &|| false),
                                );
                                assert!(rejected.is_err());
                            }
                            Ok(registration_answer(code.lock().unwrap().clone()))
                        },
                        |candidate| {
                            if index == 0 {
                                // Lose the client after receiving the prepared reply.
                                // Even the client's best-effort abort cannot reach the wire.
                                abandoned.set(true);
                                Err("synthetic_client_disconnected")
                            } else {
                                Ok(candidate.hash)
                            }
                        },
                        &confirmation,
                    );
                    if index == 0 {
                        assert_eq!(receipt.err(), Some("synthetic_client_disconnected"));
                        wait_for_expiry
                            .recv_timeout(Duration::from_secs(20))
                            .unwrap();
                        continue;
                    }
                    let mut bytes = Zeroizing::new(Vec::new());
                    receipt.unwrap().deliver(&mut *bytes).unwrap();
                    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                    assert!(value.get("password").is_none());
                    receipts.push((
                        value["id"].as_str().unwrap().to_owned(),
                        canonical_registration_password(),
                    ));
                }
                receipts
            });
            let mut prepared = false;
            let mut committed = false;
            for index in 0..3 {
                let result = owner.serve_email(
                    &mut service,
                    &mut challenges,
                    &mailer,
                    &approvals,
                    &control,
                    |_, phase| {
                        prepared |= matches!(phase, PasswordChangePhase::Prepared);
                        committed |= matches!(phase, PasswordChangePhase::Committed);
                        Ok(())
                    },
                );
                if index == 0 {
                    assert_eq!(result, Err("account_email_expired"));
                    assert!(prepared && !committed);
                    owner.current_selection(&control).unwrap();
                    assert_eq!(
                        owner.selection().unwrap().record_hash(),
                        original.record_hash()
                    );
                    expired.send(()).unwrap();
                } else {
                    result.unwrap();
                }
            }
            task.join().unwrap()
        });
        assert_eq!(service.stats().dispatched, 8);
        assert_eq!(service.stats().rejected, 1);
        assert_eq!(service.stats().accepted, 9);
        service.close().unwrap();
        assert_eq!(service.stats().pending, 0);
        assert_ne!(receipts[0].0, receipts[1].0);
        for (id, password) in receipts {
            owner
                .login(&id, &password, Instant::now(), &control)
                .unwrap()
                .logout();
        }
    });
    owner.close().unwrap();
    authority.close().unwrap();
}

#[test]
fn public_mailbox_recovery_hides_unknown_mailboxes_and_revokes_old_credentials() {
    let pki = Pki::new();
    let source = Directory::new();
    let state = Directory::new();
    let approval_file = Directory::new();
    let approvals = approvals(&approval_file, true);
    let cancelled = AtomicBool::new(false);
    let lifetime = Duration::from_secs(60);
    let control = MailControl::new(Instant::now() + lifetime, &cancelled);
    let mailbox = "recovery-public@example.test";
    let chosen = "自定义的找回密码-Playground7!";
    let mut owner = source.init(&control);
    let (id, old_password) = activate(&mut owner, &mut Mail::new(), mailbox, &control);
    let mut old = owner
        .login(&id, &old_password, Instant::now(), &control)
        .unwrap();
    let token = [8; 32];
    owner.remember_login(&old, &token).unwrap();
    let sibling = [11; 32];
    let account = parse_hex(id.strip_prefix("user:").unwrap()).unwrap();
    owner.remember_login(&old, &sibling).unwrap();
    owner.revoke_device_login(account, &sibling);
    assert!(owner.resume_login(account, &sibling).is_err());
    owner.resume_login(account, &token).unwrap().logout();
    owner.remember_login(&old, &sibling).unwrap();
    let selection = owner.current_selection(&control).unwrap();
    let instance = encode_hex(&selection.instance);
    let subject = parse_hex(id.strip_prefix("user:").unwrap()).unwrap();
    let mut authority = Authority::initialize(
        &state.path(),
        selection,
        Zeroizing::new([0x58; 32]),
        &|| Ok(()),
    )
    .unwrap();
    crate::test_support::current::serve_for(&mut authority, &pki, false, lifetime, |current| {
        owner.bind_current_authority(current, &control).unwrap();
        let directory = Mutex::new(owner);
        let network = Control::new(Instant::now(), &|| false);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let address = listener.local_addr().unwrap();
        let mut service = Service::supervised_registration(
            listener,
            password_transport(&pki),
            control.deadline(),
            &|| false,
            Service::MAX_ACCEPTED,
        )
        .unwrap();
        let client = PasswordClient::registration(
            &pki.pin(1),
            &pki.root,
            Revocations::new(&crate::test_support::peer_pki::hash(&pki.crls), &pki.crls).unwrap(),
        )
        .unwrap();
        let code = Arc::new(Mutex::new(secret("")));
        let mailer = VerificationMailer::with_transport(Capture {
            code: code.clone(),
            unknown: false,
        });
        let mut challenges = EmailChallenges::new(DEPLOYMENT).unwrap();
        let mut replacement = Zeroizing::new(Vec::new());
        for (email, works) in [("missing@example.test", false), (mailbox, true)] {
            let request = protocol::Request {
                version: 1,
                operation: protocol::Operation::Recover,
                instance: &instance,
                deployment: DEPLOYMENT,
                email,
                user: None,
                password: None,
                platform: None,
            };
            std::thread::scope(|threads| {
                let task = threads.spawn(|| {
                    let mut attempts = 0;
                    protocol::execute_with(
                        &request,
                        control.deadline(),
                        &|| Ok(()),
                        |prompt| {
                            if attempts == 0 {
                                assert!(matches!(
                                    prompt,
                                    protocol::CodePrompt::Initial(
                                        protocol::Submission::Unknown,
                                        1..=300_000
                                    )
                                ));
                            } else {
                                assert!(matches!(prompt, protocol::CodePrompt::Retry));
                            }
                            attempts += 1;
                            assert!(directory.try_lock().is_ok());
                            let code = code.lock().unwrap().clone();
                            if !works {
                                assert!(code.is_empty());
                                return Ok(protocol::CodeAnswer {
                                    code: secret("ABCDEFGHJKLMNPQR"),
                                    password: Some(secret(chosen)),
                                });
                            }
                            assert!(protocol::CodeFormat::Recovery.valid(code.as_bytes()));
                            let entered = if attempts == 1 {
                                let prefix = if code.starts_with('A') { "B" } else { "A" };
                                secret(&format!("{prefix}{}", &code[1..]))
                            } else {
                                code
                            };
                            Ok(protocol::CodeAnswer {
                                code: entered,
                                password: Some(secret(chosen)),
                            })
                        },
                        |candidate| {
                            assert!(works && directory.try_lock().is_ok());
                            Ok(candidate.hash)
                        },
                        &protocol::Confirmation::default(),
                        |body, network| {
                            let mut frame =
                                Zeroizing::new(vec![5; protocol::REGISTRATION_PROOF_BYTES]);
                            frame.extend_from_slice(body);
                            client.converse(address, "peer.ekdys.test", network, |wire| {
                                wire.send(&frame)?;
                                wire.receive()
                            })
                        },
                    )
                });
                UserDirectory::serve_shared_registration(
                    &directory,
                    &mut service,
                    &mut challenges,
                    &mailer,
                    &approvals,
                    &control,
                    |_, _| {
                        assert!(works);
                        Ok(())
                    },
                )
                .unwrap_or_else(|error| panic!("recovery server (known={works}): {error}"));
                let receipt = task
                    .join()
                    .unwrap()
                    .unwrap_or_else(|error| panic!("recovery client (known={works}): {error}"));
                if works {
                    receipt.deliver(&mut *replacement).unwrap();
                } else {
                    assert!(matches!(receipt, protocol::Receipt::VerificationEnded));
                }
            });
        }
        let value: serde_json::Value = serde_json::from_slice(&replacement).unwrap();
        assert_eq!(value["id"], id);
        let password = value["password"].as_str().unwrap();
        assert_eq!(
            password,
            ekdys_peer::account::password::user_password(chosen)
                .unwrap()
                .as_str()
        );
        let mut owner = directory.into_inner().unwrap();
        assert!(owner.resume_login(subject, &token).is_err());
        assert!(owner.resume_login(subject, &sibling).is_err());
        assert!(
            owner
                .with_session(&mut old, &control, |_, current| current())
                .is_err()
        );
        assert!(
            owner
                .login(&id, &old_password, Instant::now(), &control)
                .is_err()
        );
        owner
            .login(&id, password, Instant::now(), &control)
            .unwrap()
            .logout();
        service.close().unwrap();
        owner.retire().unwrap();
    });
    authority.close().unwrap();
}

#[test]
fn public_signed_in_rotation_runs_on_the_authenticated_connection() {
    use ekdys_peer::account::{live, password, rotation};
    let pki = Pki::new();
    let chosen = "ChangeToAUserChosen!密码-2026";
    let source = Directory::new();
    let state = Directory::new();
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = source.init(&control);
    let (id, old_password) = activate(
        &mut owner,
        &mut Mail::new(),
        "signed-in@example.test",
        &control,
    );
    let mut old = owner
        .login(&id, &old_password, Instant::now(), &control)
        .unwrap();
    let selection = owner.current_selection(&control).unwrap();
    let selected = owner.select_user(&id, &control).unwrap();
    let mut authority = Authority::initialize(
        &state.path(),
        selection,
        Zeroizing::new([0x58; 32]),
        &|| Ok(()),
    )
    .unwrap();
    current::serve_mailbox(&mut authority, &pki, |current| {
        owner.bind_current_authority(current, &control).unwrap();
        let directory = Mutex::new(owner);
        let lifetime = live::Lifetime::new(Instant::now());
        let network = Control::for_live(&lifetime, &|| false);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let address = listener.local_addr().unwrap();
        let token = [8; 32];
        let receipt = std::thread::scope(|threads| {
            let task = threads.spawn(|| {
                let lifetime = live::Lifetime::new(Instant::now());
                let network = Control::for_live(&lifetime, &|| false);
                let client = PasswordClient::new(
                    &pki.pin(1),
                    &pki.root,
                    Revocations::new(&crate::test_support::peer_pki::hash(&pki.crls), &pki.crls)
                        .unwrap(),
                    true,
                )
                .unwrap();
                client
                    .converse(address, "peer.ekdys.test", &network, |wire| {
                        password::login_public(
                            wire,
                            &selected,
                            password::Credential::Remember(
                                old_password.clone(),
                                Zeroizing::new(token),
                            ),
                            |session| {
                                let confirmation = rotation::Confirmation::default();
                                let wrong = if old_password.starts_with('0') {
                                    "1"
                                } else {
                                    "0"
                                }
                                .repeat(64);
                                assert!(
                                    session
                                        .replace_password(
                                            selected.user,
                                            &wrong,
                                            Some(chosen),
                                            &confirmation
                                        )?
                                        .is_none()
                                );
                                session.whoami()?;
                                session.replace_password(
                                    selected.user,
                                    &old_password,
                                    Some(chosen),
                                    &confirmation,
                                )
                            },
                        )
                    })
                    .unwrap()
                    .unwrap()
            });
            UserDirectory::serve_shared_password_session(
                &directory,
                password_transport(&pki)
                    .accept(&listener, &network)
                    .unwrap(),
                &network,
                &control,
            )
            .unwrap();
            task.join().unwrap()
        });
        let mut output = Zeroizing::new(Vec::new());
        receipt.deliver(&mut *output).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(value["id"], id);
        assert_eq!(
            value["password"].as_str(),
            Some(password::user_password(chosen).unwrap().as_str())
        );
        let mut owner = directory.into_inner().unwrap();
        assert!(owner.resume_login(selected.user, &token).is_err());
        assert!(
            owner
                .with_session(&mut old, &control, |_, current| current())
                .is_err()
        );
        assert!(
            owner
                .login(&id, &old_password, Instant::now(), &control)
                .is_err()
        );
        owner
            .login(
                &id,
                value["password"].as_str().unwrap(),
                Instant::now(),
                &control,
            )
            .unwrap()
            .logout();
        owner.retire().unwrap();
    });
    authority.close().unwrap();
}

#[test]
fn same_account_live_devices_confirm_and_clear_connections() {
    use ekdys_peer::account::{
        live, password,
        presence::{ConnectionDirection, ConnectionRequest, ConnectionState, Platform},
    };
    let pki = Pki::new();
    let source = Directory::new();
    let state = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = source.init(&control);
    let (id, secret) = activate(
        &mut owner,
        &mut Mail::new(),
        "devices@example.test",
        &control,
    );
    let selected = owner.select_user(&id, &control).unwrap();
    let mut authority = Authority::initialize(
        &state.path(),
        owner.current_selection(&control).unwrap(),
        Zeroizing::new([0x27; 32]),
        &|| Ok(()),
    )
    .unwrap();
    current::serve_mailbox(&mut authority, &pki, |current| {
        owner.bind_current_authority(current, &control).unwrap();
        let observed = owner.connections().unwrap();
        let admission = owner.connection_admission().unwrap();
        let directory = Mutex::new(owner);
        let life = live::Lifetime::new(Instant::now());
        let network = Control::for_live(&life, &|| false);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network)
            .unwrap()
            .with_admission(admission);
        let address = listener.local_addr().unwrap();
        let endpoint = || {
            PasswordClient::new(
                &pki.pin(1),
                &pki.root,
                Revocations::new(&crate::test_support::peer_pki::hash(&pki.crls), &pki.crls)
                    .unwrap(),
                true,
            )
            .unwrap()
        };
        std::thread::scope(|scope| {
            let serve = || {
                let life = live::Lifetime::new(Instant::now());
                let network = Control::for_live(&life, &|| false);
                UserDirectory::serve_shared_password_session(
                    &directory,
                    password_transport(&pki)
                        .accept(&listener, &network)
                        .unwrap(),
                    &network,
                    &control,
                )
                .unwrap();
            };
            let first = scope.spawn(serve);
            let second = scope.spawn(serve);
            endpoint()
                .converse(address, "peer.ekdys.test", &network, |wire| {
                    password::login_public(
                        wire,
                        &selected,
                        password::Credential::Remember(secret.clone(), Zeroizing::new([9; 32])),
                        |desktop| {
                            assert_eq!(
                                desktop.device_connection(&ConnectionRequest::Status)?,
                                None
                            );
                            assert!(desktop.device_presence(Some(Platform::Macos))?.visible);
                            assert_eq!(
                                observed.snapshot(selected.user)?.addresses,
                                vec![std::net::Ipv4Addr::LOCALHOST]
                            );
                            endpoint().converse(
                                address,
                                "peer.ekdys.test",
                                &network,
                                |second| {
                                    password::login_public(
                                        second,
                                        &selected,
                                        password::Credential::Remember(
                                            secret.clone(),
                                            Zeroizing::new([10; 32]),
                                        ),
                                        |phone| {
                                            let list =
                                                phone.device_presence(Some(Platform::Android))?;
                                            assert_eq!(
                                                observed.snapshot(selected.user)?.addresses,
                                                vec![std::net::Ipv4Addr::LOCALHOST; 2]
                                            );
                                            assert_eq!(list.devices.len(), 1);
                                            assert_eq!(list.devices[0].platform, Platform::Macos);
                                            let invite = ConnectionRequest::Invite {
                                                device: list.devices[0].id.clone(),
                                            };
                                            let pending =
                                                phone.device_connection(&invite)?.unwrap();
                                            assert_eq!(
                                                pending.direction,
                                                ConnectionDirection::Outgoing
                                            );
                                            assert_eq!(pending.state, ConnectionState::Pending);
                                            let incoming = desktop
                                                .device_presence(Some(Platform::Macos))?
                                                .connection_status
                                                .unwrap()
                                                .connection
                                                .unwrap();
                                            assert_eq!(incoming.id, pending.id);
                                            assert_eq!(
                                                incoming.direction,
                                                ConnectionDirection::Incoming
                                            );
                                            assert_eq!(incoming.device.platform, Platform::Android);
                                            let accept =
                                                ConnectionRequest::Accept { id: pending.id };
                                            assert_eq!(phone.device_connection(&accept)?, None);
                                            assert_eq!(phone.device_connection(&invite)?, None);
                                            let confirmed =
                                                desktop.device_connection(&accept)?.unwrap();
                                            assert_eq!(confirmed.state, ConnectionState::Confirmed);
                                            assert_eq!(
                                                desktop.device_connection(&accept)?,
                                                Some(confirmed.clone())
                                            );
                                            assert_eq!(
                                                phone
                                                    .device_connection(&ConnectionRequest::Status)?
                                                    .unwrap()
                                                    .state,
                                                ConnectionState::Confirmed
                                            );
                                            let list = desktop.device_presence(None)?;
                                            assert!(!list.visible);
                                            assert_eq!(list.devices[0].platform, Platform::Android);
                                            assert!(
                                                list.connection_status
                                                    .unwrap()
                                                    .connection
                                                    .is_none()
                                            );
                                            assert_eq!(
                                                phone.device_connection(
                                                    &ConnectionRequest::Status
                                                )?,
                                                None
                                            );
                                            assert!(
                                                phone
                                                    .device_presence(Some(Platform::Android))?
                                                    .devices
                                                    .is_empty()
                                            );
                                            desktop.whoami()?;
                                            assert!(
                                                desktop
                                                    .device_presence(Some(Platform::Macos))?
                                                    .visible
                                            );
                                            let replacement =
                                                phone.device_connection(&invite)?.unwrap();
                                            assert_ne!(replacement.id, confirmed.id);
                                            let stale_close =
                                                ConnectionRequest::Close { id: confirmed.id };
                                            assert_eq!(
                                                desktop.device_connection(&stale_close)?,
                                                None
                                            );
                                            assert_eq!(
                                                phone.device_connection(
                                                    &ConnectionRequest::Status
                                                )?,
                                                Some(replacement.clone())
                                            );
                                            let close =
                                                ConnectionRequest::Close { id: replacement.id };
                                            assert_eq!(phone.device_connection(&close)?, None);
                                            assert_eq!(
                                                desktop.device_connection(
                                                    &ConnectionRequest::Status
                                                )?,
                                                None
                                            );
                                            assert!(phone.device_connection(&invite)?.is_some());
                                            phone.logout()
                                        },
                                    )
                                },
                            )?;
                            assert_eq!(
                                desktop.device_connection(&ConnectionRequest::Status)?,
                                None
                            );
                            desktop.whoami()?;
                            desktop.logout()
                        },
                    )
                })
                .unwrap();
            first.join().unwrap();
            second.join().unwrap();
            assert!(
                observed
                    .snapshot(selected.user)
                    .unwrap()
                    .addresses
                    .is_empty()
            );
        });
    });
}
