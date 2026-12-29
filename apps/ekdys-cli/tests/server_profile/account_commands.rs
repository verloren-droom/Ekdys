//! One real CLI and pinned TLS journey through both platform custody paths.

use super::{
    DEPLOYMENT, INSTANCE, cli,
    private_channel::{channel, finish},
    profile, refused, serve,
};
use ekdys_cli::{
    account_channel::{FrontendCredential, FrontendFrames, FrontendLogin},
    server_channel::LocalCipher,
};
use ekdys_core::encoding::encode_hex;
use ekdys_peer::account::{
    announcement, avatar, email,
    management::{self, Participant},
    password, presence, profile as account_profile_wire,
    registration::Status,
    rotation,
};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener},
    process::Stdio,
    thread,
};
use zeroize::Zeroizing;

const PASSWORD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const RESUME: [u8; 32] = [10; 32];
const DEVICE_LISTING: &str =
    r#"{"visible":false,"devices":[],"connectionStatus":{"connection":null}}"#;

#[test]
fn registration_status_keeps_the_selected_tls_service_and_private_channel() {
    let pki = super::Pki::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut selected = profile(&listener, &pki);
    selected["account_authority"] = encode_hex(&INSTANCE).into();
    selected["account_deployment"] = encode_hex(&DEPLOYMENT).into();
    selected["registration_authority"] = "03".repeat(32).into();
    selected["registration_port"] = listener.local_addr().unwrap().port().to_string().into();
    let profile = selected.to_string();
    let selection =
        ekdys_cli::server_profile::ServerProfile::parse_public(profile.as_bytes()).unwrap();
    let reference = selection.connection_reference();
    let digest = reference["connectionSha256"].as_str().unwrap();
    let refusal = cli()
        .args(["server", "register-public", digest])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    refused(refusal, "local_channel_required");

    let mut command = cli();
    command
        .args(["server", "register-public", digest])
        .stderr(Stdio::piped());
    let (mut input, mut output) = channel(&mut command);
    let key = [9; 32];
    let cipher = LocalCipher::new(Zeroizing::new(key), digest).unwrap();
    let request = serde_json::json!({
        "profile": profile,
        "connectionSha256": digest,
        "mailbox": "fixture@example.test",
        "query": true,
        "proof": "0a".repeat(email::REGISTRATION_PROOF_BYTES),
    });
    let sealed = cipher
        .seal(0, Zeroizing::new(request.to_string().into_bytes()))
        .unwrap();
    assert!(key.len() + 4 + sealed.len() < 4096);
    thread::scope(|threads| {
        let peer = threads.spawn(|| {
            serve(listener, &pki, b"ekdys-peer/1", |session| {
                let scope = email::REGISTRATION_SCOPE.as_bytes();
                let mut preface = b"EkdysPeer\x01".to_vec();
                preface.push(scope.len() as u8);
                preface.extend_from_slice(scope);
                let mut offered = vec![0; preface.len()];
                session.read_exact(&mut offered)?;
                assert_eq!(offered, preface);
                session.write_all(&preface)?;
                session.flush()?;
                let mut length = [0; 4];
                session.read_exact(&mut length)?;
                let length = u32::from_be_bytes(length) as usize;
                assert!((email::REGISTRATION_PROOF_BYTES + 1..=4096).contains(&length));
                let mut body = Zeroizing::new(vec![0; length]);
                session.read_exact(&mut body)?;
                assert_eq!(
                    &body[..email::REGISTRATION_PROOF_BYTES],
                    &[10; email::REGISTRATION_PROOF_BYTES]
                );
                let request =
                    email::Request::parse(&body[email::REGISTRATION_PROOF_BYTES..]).unwrap();
                assert!(request.operation == email::Operation::RegistrationStatus);
                assert_eq!(request.instance, "03".repeat(32));
                assert_eq!(request.deployment, encode_hex(&DEPLOYMENT));
                assert_eq!(request.email, "fixture@example.test");
                let response = email::registration_status(&[7; 16], Status::PendingApproval);
                session.write_all(&(response.len() as u32).to_be_bytes())?;
                session.write_all(&response)?;
                session.conn.send_close_notify();
                session.flush()?;
                // Finish both directions of TLS before closing TCP. Windows
                // can reset a socket closed with the client's alert unread.
                assert_eq!(session.read(&mut [0; 1])?, 0);
                Ok(())
            })
        });
        let child = command.spawn().unwrap();
        drop(command);
        let sent = input
            .write_all(&key)
            .and_then(|()| input.write_all(&(sealed.len() as u32).to_be_bytes()))
            .and_then(|()| input.write_all(&sealed));
        let result = finish(child);
        drop(input);
        sent.unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stdout.is_empty() && result.stderr.is_empty());
        peer.join().unwrap().unwrap();
    });
    let mut header = [0; 5];
    output.read_exact(&mut header).unwrap();
    assert_eq!(header[0], 2);
    let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
    assert!((49..=512).contains(&length));
    let mut bytes = vec![0; length];
    output.read_exact(&mut bytes).unwrap();
    assert_eq!(
        &*cipher.open(2, &bytes).unwrap(),
        br#"{"state":"pending-approval"}"#
    );
    assert_eq!(output.read(&mut [0]).unwrap(), 0);
}

#[test]
fn installed_desktop_worker_registers_and_recovers_over_the_private_channel() {
    use email::Operation;
    use std::time::Instant;
    let Some(program) = std::env::var_os("EKDYS_TEST_ACCOUNT_WORKER") else {
        return;
    };
    let pki = super::Pki::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut selected = profile(&listener, &pki);
    selected["account_authority"] = encode_hex(&INSTANCE).into();
    selected["account_deployment"] = encode_hex(&DEPLOYMENT).into();
    selected["registration_authority"] = "03".repeat(32).into();
    selected["registration_port"] = listener.local_addr().unwrap().port().to_string().into();
    let profile = selected.to_string();
    let reference = ekdys_cli::server_profile::ServerProfile::parse_public(profile.as_bytes())
        .unwrap()
        .connection_reference();
    thread::scope(|threads| {
        let peer = threads.spawn(|| {
            let flow = [7; 16];
            let mut proof = None;
            let mut exchange = |handle: &dyn Fn(&[u8]) -> Vec<u8>| {
                serve(listener.try_clone()?, &pki, b"ekdys-peer/1", |session| {
                    let scope = email::REGISTRATION_SCOPE.as_bytes();
                    let mut preface = b"EkdysPeer\x01".to_vec();
                    preface.push(scope.len() as u8);
                    preface.extend_from_slice(scope);
                    let mut offered = vec![0; preface.len()];
                    session.read_exact(&mut offered)?;
                    assert_eq!(offered, preface);
                    session.write_all(&preface)?;
                    session.flush()?;
                    let body = read_peer_frame(session)?;
                    let (key, request) = body.split_at(email::REGISTRATION_PROOF_BYTES);
                    assert_ne!(key, &[0; 32]);
                    assert_eq!(key, proof.get_or_insert_with(|| key.to_vec()).as_slice());
                    send_peer_frame(session, &handle(request))?;
                    session.conn.send_close_notify();
                    session.flush()?;
                    assert_eq!(session.read(&mut [0; 1])?, 0);
                    Ok(())
                })
            };
            for operation in [
                Operation::RegistrationApplication,
                Operation::RegistrationStatus,
                Operation::Register,
                Operation::Recover,
            ] {
                exchange(&|body| {
                    let request = email::Request::parse(body).unwrap();
                    assert!(request.operation == operation);
                    assert_eq!(request.email, "Fixture@example.test");
                    match operation {
                        Operation::RegistrationApplication => {
                            email::registration_status(&flow, Status::PendingApproval).to_vec()
                        }
                        Operation::RegistrationStatus => {
                            email::registration_status(&flow, Status::Approved).to_vec()
                        }
                        _ => email::issued(
                            &flow,
                            email::Submission::Accepted,
                            Instant::now() + email::LIFETIME,
                        )
                        .unwrap()
                        .to_vec(),
                    }
                })?;
                let recovery = operation == Operation::Recover;
                if operation == Operation::Register {
                    exchange(&|body| {
                        assert_eq!(
                            email::step(body, &flow, 2, 23).unwrap(),
                            b"00000000test-passphrase"
                        );
                        email::CodeRejection::Retry.reply(&flow).to_vec()
                    })?;
                } else if !recovery {
                    continue;
                }
                let candidate = ekdys_peer::account::Candidate {
                    hash: [4; 32],
                    revision: 3,
                };
                exchange(&|body| {
                    let code = if recovery {
                        "ABCDEFGH23456789"
                    } else {
                        "12345678"
                    };
                    let answer = format!("{code}test-passphrase");
                    assert_eq!(
                        email::step(body, &flow, 2, answer.len()).unwrap(),
                        answer.as_bytes()
                    );
                    candidate.bytes().unwrap()
                })?;
                exchange(&|body| {
                    assert_eq!(email::step(body, &flow, 3, 32).unwrap(), &candidate.hash);
                    let mut record = json!({"id":format!("user:{}", "07".repeat(16)), "role":"user",
                        "recordHash":encode_hex(&candidate.hash), "revision":candidate.revision});
                    if recovery {
                        record["password"] = password::user_password("test-passphrase")
                            .unwrap()
                            .as_str()
                            .into();
                    }
                    serde_json::to_vec(&record).unwrap()
                })?;
            }
            Ok::<_, io::Error>(())
        });
        let mut child = std::process::Command::new(program)
            .arg(reference["connectionSha256"].as_str().unwrap())
            .arg("email")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "{}", selected["origin"].as_str().unwrap()).unwrap();
        input.write_all(profile.as_bytes()).unwrap();
        drop(input);
        let output = finish(child);
        assert!(output.status.success(), "desktop email: {}", output.status);
        peer.join().unwrap().unwrap();
    });
}

#[test]
fn administrator_status_uses_verified_private_channel_and_selected_tls_service() {
    let pki = super::Pki::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut selected = profile(&listener, &pki);
    selected["account_authority"] = encode_hex(&INSTANCE).into();
    selected["account_deployment"] = encode_hex(&DEPLOYMENT).into();
    selected["account_role"] = "administrator".into();
    let profile = selected.to_string();
    let reference = ekdys_cli::server_profile::ServerProfile::parse_public(profile.as_bytes())
        .unwrap()
        .connection_reference();
    let digest = reference["connectionSha256"].as_str().unwrap();
    refused(
        cli()
            .args(["server", "manage-public", digest])
            .stdin(Stdio::null())
            .output()
            .unwrap(),
        "local_channel_required",
    );

    let mut command = cli();
    command
        .args(["server", "manage-public", digest])
        .stderr(Stdio::piped());
    let (mut input, mut output) = channel(&mut command);
    let root = [9; 32];
    let cipher = LocalCipher::new(Zeroizing::new(root), digest).unwrap();
    let request = serde_json::json!({
        "profile": profile, "connectionSha256": digest,
        "user": format!("user:{}", "07".repeat(16)), "password": "a".repeat(64),
        "action": management::Action::Status,
    });
    let sealed = cipher
        .seal(0, Zeroizing::new(request.to_string().into_bytes()))
        .unwrap();
    thread::scope(|threads| {
        let peer = threads.spawn(|| {
            serve(listener, &pki, b"ekdys-peer/1", |session| {
                let selected = authenticate_subject(
                    session,
                    management::PASSWORD_SCOPE,
                    |bytes| assert_eq!(bytes, PASSWORD.as_bytes()),
                    management::identity,
                )?;
                let request = management::Request::parse(&read_peer_frame(session)?).unwrap();
                assert_eq!(request.action, management::Action::Status);
                let hash = request.confirmation(&selected).unwrap();
                let response = management::response(
                    &hash,
                    &serde_json::json!({"state":"running"}),
                    management::MAX_BYTES,
                )
                .unwrap();
                send_peer_frame(session, &response)?;
                session.conn.send_close_notify();
                session.flush()?;
                assert_eq!(session.read(&mut [0; 1])?, 0);
                Ok(())
            })
        });
        let child = command.spawn().unwrap();
        drop(command);
        let sent = input
            .write_all(&root)
            .and_then(|()| input.write_all(&(sealed.len() as u32).to_be_bytes()))
            .and_then(|()| input.write_all(&sealed));
        let result = finish(child);
        drop(input);
        sent.unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stdout.is_empty() && result.stderr.is_empty());
        peer.join().unwrap().unwrap();
    });
    let mut header = [0; 5];
    output.read_exact(&mut header).unwrap();
    assert_eq!(header[0], 2);
    let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
    assert!((49..=4096).contains(&length));
    let mut envelope = vec![0; length];
    output.read_exact(&mut envelope).unwrap();
    let result: serde_json::Value =
        serde_json::from_slice(&cipher.open(2, &envelope).unwrap()).unwrap();
    assert_eq!(result, serde_json::json!({"state":"running"}));
}

#[test]
fn public_password_login_keeps_the_authenticated_session_through_logout() {
    public_password_login(&[PASSWORD.as_bytes()], |threads, digest, profile| {
        cli_account_session(threads, digest, profile, LoginCredential::Password);
    });
}

#[test]
fn public_account_remember_and_resume_use_the_same_protected_entry() {
    let mut remembered = Zeroizing::new(PASSWORD.as_bytes().to_vec());
    remembered.extend_from_slice(&RESUME);
    public_password_login(&[&remembered, &RESUME], |threads, digest, profile| {
        cli_account_session(threads, digest, profile.clone(), LoginCredential::Remember);
        cli_account_session(threads, digest, profile, LoginCredential::Resume);
    });
}

#[test]
fn installed_desktop_worker_confirms_management_and_revokes_the_admin_session() {
    let Some(program) = std::env::var_os("EKDYS_TEST_ACCOUNT_WORKER") else {
        return;
    };
    let pki = super::Pki::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let (profile, reference) = account_profile(&listener, &pki, true);
    thread::scope(|threads| {
        let peer = threads.spawn(|| {
            use management::Action;
            for (action, revoke) in [
                (Action::Status, false),
                (Action::Stop, false),
                (Action::Status, true),
            ] {
                serve(listener.try_clone()?, &pki, b"ekdys-peer/1", |session| {
                    let selected = authenticate_subject(
                        session,
                        management::PASSWORD_SCOPE,
                        |bytes| {
                            if revoke {
                                assert_eq!(bytes[0], 1);
                                assert_eq!(&bytes[1..], RESUME);
                            } else {
                                assert_eq!(bytes, RESUME);
                            }
                        },
                        management::identity,
                    )?;
                    let request = management::Request::parse(&read_peer_frame(session)?).unwrap();
                    assert_eq!(request.action, action);
                    let hash = request.confirmation(&selected).unwrap();
                    if action.changes_state() {
                        send_peer_frame(session, &hash)?;
                        assert_eq!(&*read_peer_frame(session)?, &hash);
                    }
                    let status = serde_json::json!({"state": "stopped", "generation": 1});
                    send_peer_frame(
                        session,
                        &management::response(&hash, &status, management::MAX_BYTES).unwrap(),
                    )?;
                    session.conn.send_close_notify();
                    session.flush()?;
                    assert_eq!(session.read(&mut [0; 1])?, 0);
                    Ok(())
                })?;
            }
            Ok::<(), io::Error>(())
        });
        let mut child = std::process::Command::new(program)
            .args([reference["connectionSha256"].as_str().unwrap(), "admin"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "{}", reference["origin"].as_str().unwrap()).unwrap();
        input.write_all(profile.as_bytes()).unwrap();
        drop(input);
        let result = finish(child);
        assert!(
            result.status.success(),
            "administrator worker: {}",
            result.status
        );
        peer.join().unwrap().unwrap();
    });
}

#[test]
fn installed_desktop_worker_drives_the_private_account_session() {
    let Some(program) = std::env::var_os("EKDYS_TEST_ACCOUNT_WORKER") else {
        return;
    };
    public_password_login(&[&RESUME], |_, digest, profile| {
        let mut child = std::process::Command::new(program)
            .arg(digest)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let fields: Value = serde_json::from_str(&profile).unwrap();
        writeln!(input, "{}", fields["origin"].as_str().unwrap()).unwrap();
        input.write_all(profile.as_bytes()).unwrap();
        drop(input);
        let output = finish(child);
        assert!(output.status.success(), "desktop worker: {}", output.status);
    });
}

#[test]
fn installed_desktop_worker_switches_profiles_and_cancels_before_delivery() {
    let Some(program) = std::env::var_os("EKDYS_TEST_ACCOUNT_WORKER") else {
        return;
    };
    let pki = super::Pki::new();
    let first = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let second = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut command = std::process::Command::new(program);
    let mut selections = String::new();
    for listener in [&first, &second] {
        let (profile, reference) = account_profile(listener, &pki, false);
        command.arg(reference["connectionSha256"].as_str().unwrap());
        selections.push_str(reference["origin"].as_str().unwrap());
        selections.push('\n');
        selections.push_str(&profile);
        selections.push('\n');
    }
    // Two live servers with the same account ID. Only the first profile can
    // authenticate with the original recovery credential.
    thread::scope(|threads| {
        for (listener, resume) in [(&first, true), (&second, false)] {
            let pki = &pki;
            threads.spawn(move || {
                for _ in 0..2 {
                    serve(
                        listener.try_clone().unwrap(),
                        pki,
                        ekdys_peer::account::live::ALPN,
                        |session| {
                            authenticate_subject(
                                session,
                                "dev.ekdys.account-live-password-only",
                                |bytes| {
                                    if resume {
                                        assert_eq!(bytes, RESUME);
                                    } else {
                                        assert_eq!(bytes.len(), PASSWORD.len() + RESUME.len());
                                        assert!(bytes.starts_with(PASSWORD.as_bytes()));
                                    }
                                },
                                password::identity,
                            )?;
                            // The worker closes the old CLI on handover or cancellation.
                            match session.read(&mut [0]) {
                                Ok(0) => Ok(()),
                                Err(error)
                                    if matches!(
                                        error.kind(),
                                        io::ErrorKind::UnexpectedEof
                                            | io::ErrorKind::ConnectionReset
                                            | io::ErrorKind::ConnectionAborted
                                    ) =>
                                {
                                    Ok(())
                                }
                                _ => panic!(
                                    "retired session remained active or received another command"
                                ),
                            }
                        },
                    )
                    .unwrap();
                }
            });
        }
        let mut child = command.stdin(Stdio::piped()).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(selections.as_bytes())
            .unwrap();
        let output = finish(child);
        assert!(output.status.success(), "desktop switch: {}", output.status);
    });
}

#[derive(Clone, Copy)]
enum LoginCredential {
    Password,
    Remember,
    Resume,
}

#[test]
fn administrator_devices_work_without_a_plugin_library() {
    let pki = super::Pki::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let (profile, reference) = account_profile(&listener, &pki, true);
    let digest = reference["connectionSha256"].as_str().unwrap();
    thread::scope(|threads| {
        let server = threads.spawn(|| {
            let checked = || {
                (Participant::Check, json!({"state":"authenticated","devices":true,"deviceConnections":true}))
            };
            let exchanges = [
                checked(),
                checked(),
                (
                    Participant::Presence { platform: None, connection_status: true },
                    json!({"state":"presence","listing":serde_json::from_str::<Value>(DEVICE_LISTING).unwrap()}),
                ),
                (
                    Participant::Connection { request: presence::ConnectionRequest::Status },
                    json!({"state":"connection","connection":null}),
                ),
            ];
            let credential = management::participant_key(&RESUME);
            for (action, reply) in exchanges {
                serve(listener.try_clone()?, &pki, b"ekdys-peer/1", |session| {
                    let selected = authenticate_subject(
                        session,
                        management::PASSWORD_SCOPE,
                        |bytes| assert_eq!(bytes, &*credential),
                        management::identity,
                    )?;
                    let request = management::Request::parse(&read_peer_frame(session)?).unwrap();
                    assert_eq!(request.action, management::Action::Participant(action));
                    let hash = request.confirmation(&selected).unwrap();
                    send_peer_frame(session, &management::response(&hash, &reply, management::MAX_BYTES).unwrap())?;
                    session.conn.send_close_notify();
                    session.flush()?;
                    assert_eq!(session.read(&mut [0; 1])?, 0);
                    Ok(())
                })?;
            }
            Ok::<(), io::Error>(())
        });
        cli_account_session(threads, digest, profile, LoginCredential::Resume);
        server.join().unwrap().unwrap();
    });
}

fn cli_account_session<'scope, 'env: 'scope>(
    threads: &'scope thread::Scope<'scope, 'env>,
    digest: &'env str,
    profile: String,
    credential: LoginCredential,
) {
    let mut command = cli();
    command
        .args(["server", "connect-public-account", digest])
        .stderr(Stdio::piped());
    let (input, output) = channel(&mut command);
    let child = command.spawn().unwrap();
    drop(command);
    let launcher =
        threads.spawn(move || exchange_login(input, output, profile, digest, credential));
    let result = finish(child);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.stdout.is_empty() && result.stderr.is_empty());
    launcher.join().unwrap().unwrap();
}

#[cfg(unix)]
#[test]
fn native_account_library_reuses_the_authenticated_session_without_a_cli_process() {
    use ekdys_cli::account_channel::{PreparedLogin, open_cipher};
    use ekdys_executor::local_channel::LocalChannel;
    use std::{
        os::{fd::AsFd, unix::net::UnixStream},
        time::Duration,
    };

    public_password_login(&[PASSWORD.as_bytes()], |threads, digest, profile| {
        let (caller, adapter) = UnixStream::pair().unwrap();
        caller
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        caller
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let input = caller.try_clone().unwrap();
        let launcher = threads.spawn(move || {
            exchange_login(input, caller, profile, digest, LoginCredential::Password)
        });
        let mut transport = LocalChannel::new(adapter.as_fd()).unwrap();
        let cipher = open_cipher(digest, &mut transport).unwrap();
        let login = PreparedLogin::read(digest, &cipher, &mut transport).unwrap();
        login.run(None, &cipher, &mut transport).unwrap();
        drop(adapter);
        launcher.join().unwrap().unwrap();
    });
}

fn public_password_login(
    credentials: &[&[u8]],
    connect: impl for<'scope, 'env> FnOnce(&'scope thread::Scope<'scope, 'env>, &'env str, String),
) {
    let pki = super::Pki::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let (profile, reference) = account_profile(&listener, &pki, false);
    let digest = reference["connectionSha256"].as_str().unwrap();
    thread::scope(|threads| {
        let server = threads.spawn(|| {
            for credential in credentials {
                serve(
                    listener.try_clone()?,
                    &pki,
                    ekdys_peer::account::live::ALPN,
                    |session| {
                        let selected = authenticate_subject(
                            session,
                            "dev.ekdys.account-live-password-only",
                            |bytes| assert_eq!(bytes, *credential),
                            password::identity,
                        )?;
                        let command = |seq: u64, opcode: u8| {
                            let mut prefix = vec![opcode];
                            prefix.extend_from_slice(&seq.to_be_bytes());
                            prefix
                        };
                        assert_eq!(&*read_peer_frame(session)?, &command(1, 1));
                        let mut identity = command(1, 1);
                        identity.extend_from_slice(&password::identity(&selected).unwrap());
                        send_peer_frame(session, &identity)?;
                        let mut presence = command(2, presence::COMMAND);
                        assert_eq!(&*read_peer_frame(session)?, presence.as_slice());
                        assert_eq!(&*read_peer_frame(session)?, b"null");
                        presence.extend_from_slice(DEVICE_LISTING.as_bytes());
                        send_peer_frame(session, &presence)?;
                        assert_eq!(&*read_peer_frame(session)?, &command(3, presence::CONNECTION));
                        assert_eq!(&*read_peer_frame(session)?, br#"{"action":"status"}"#);
                        let mut connection = command(3, presence::CONNECTION);
                        connection.extend_from_slice(b"null");
                        send_peer_frame(session, &connection)?;
                        assert_eq!(&*read_peer_frame(session)?, &command(4, account_profile_wire::READ));
                        let mailbox = b"member@example.test";
                        let mut profile = command(4, account_profile_wire::READ);
                        profile.extend_from_slice(&[1, 1, mailbox.len() as u8]);
                        profile.extend_from_slice(mailbox);
                        profile.extend_from_slice(b"Member");
                        send_peer_frame(session, &profile)?;
                        send_peer_frame(session, br#"{"avatar":"none","nickname":"published","avatarWait":0,"nicknameWait":0,"submission":null}"#)?;
                        send_peer_frame(session, &(avatar::FRAME_BYTES as u32).to_be_bytes())?;
                        let mut pixels = vec![0; avatar::FRAME_BYTES];
                        pixels[1] = 40;
                        for chunk in pixels.chunks(4096) {
                            send_peer_frame(session, chunk)?;
                        }
                        assert_eq!(&*read_peer_frame(session)?, &command(5, account_profile_wire::WRITE_NICKNAME));
                        assert_eq!(&*read_peer_frame(session)?, b"\x03New");
                        send_peer_frame(session, &[command(5, account_profile_wire::WRITE_NICKNAME), vec![1]].concat())?;
                        assert_eq!(&*read_peer_frame(session)?, &command(6, avatar::WRITE));
                        assert_eq!(&*read_peer_frame(session)?, &(pixels.len() as u32).to_be_bytes());
                        for chunk in pixels.chunks(4096) {
                            assert_eq!(&*read_peer_frame(session)?, chunk);
                        }
                        send_peer_frame(session, &[command(6, avatar::WRITE), vec![2]].concat())?;
                        assert_eq!(&*read_peer_frame(session)?, &command(7, account_profile_wire::WITHDRAW_AVATAR));
                        assert_eq!(&*read_peer_frame(session)?, &[8; 16]);
                        send_peer_frame(session, &[command(7, account_profile_wire::WITHDRAW_AVATAR), vec![1]].concat())?;
                        let poll = command(8, announcement::READ);
                        assert_eq!(&*read_peer_frame(session)?, &poll);
                        assert_eq!(&*read_peer_frame(session)?, br#"{"ack":null,"showing":null}"#);
                        let mut notice = poll.to_vec();
                        notice.extend_from_slice(&announcement_fixture().to_string().into_bytes());
                        send_peer_frame(session, &notice)?;
                        assert_eq!(&*read_peer_frame(session)?, &command(9, rotation::REPLACE));
                        let mut replacement = PASSWORD.as_bytes().to_vec();
                        replacement.extend_from_slice(b"\x01new-Passphrase");
                        assert_eq!(&*read_peer_frame(session)?, &replacement);
                        send_peer_frame(session, &[0])?;
                        assert_eq!(&*read_peer_frame(session)?, &command(10, 2));
                        send_peer_frame(session, &command(10, 2))?;
                        session.conn.send_close_notify();
                        session.flush()?;
                        assert_eq!(session.read(&mut [0; 1])?, 0);
                        Ok(())
                    },
                )?;
            }
            Ok::<_, io::Error>(())
        });

        connect(threads, digest, profile);
        server.join().unwrap().unwrap();
    });
}

fn announcement_fixture() -> Value {
    json!({"active": false, "notice": {
        "id": "03".repeat(16), "style": "dialog", "publishedAt": 1,
        "title": "Update", "text": "\"".repeat(announcement::MAX_TEXT_BYTES),
    }})
}

fn account_profile(
    listener: &TcpListener,
    pki: &super::Pki,
    administrator: bool,
) -> (String, Value) {
    let mut selected = profile(listener, pki);
    selected["account_authority"] = encode_hex(&INSTANCE).into();
    selected["account_deployment"] = encode_hex(&DEPLOYMENT).into();
    if administrator {
        selected["account_role"] = "administrator".into();
    }
    let profile = selected.to_string();
    let reference = ekdys_cli::server_profile::ServerProfile::parse_public(profile.as_bytes())
        .unwrap()
        .connection_reference();
    (profile, reference)
}

fn exchange_login(
    mut input: impl Write,
    mut output: impl Read,
    profile: String,
    digest: &str,
    credential: LoginCredential,
) -> io::Result<()> {
    let codec = FrontendFrames::begin(digest, &mut input).map_err(io::Error::other)?;
    let user = format!("user:{}", "07".repeat(16));
    let login = FrontendLogin::new(&profile, digest).map_err(io::Error::other)?;
    let token = Zeroizing::new(encode_hex(&RESUME));
    let credential = match credential {
        LoginCredential::Password => FrontendCredential::Password {
            password: PASSWORD,
            remember: None,
        },
        LoginCredential::Remember => FrontendCredential::Password {
            password: PASSWORD,
            remember: Some(&token),
        },
        LoginCredential::Resume => FrontendCredential::Resume { resume: &token },
    };
    login
        .send(&codec, &mut input, &user, credential, None)
        .map_err(io::Error::other)?;
    let administrator = ekdys_cli::server_profile::ServerProfile::parse_public(profile.as_bytes())
        .map_err(io::Error::other)?
        .administrator_profile();
    let mut session = login
        .receive(codec, &mut output, &user)
        .map_err(io::Error::other)?;
    assert_eq!(session.id(), user);
    assert!(session.traffic().uploaded > 0 && session.traffic().downloaded > 0);
    session
        .check(&mut input, &mut output)
        .map_err(io::Error::other)?;
    for invalid in [
        json!({"operation":"open"}),
        json!({"operation":"open","sha256":"01".repeat(32),"package":"other"}),
        json!({"operation":"presence","library":"other"}),
    ] {
        assert_eq!(
            session.workspace(&mut input, &mut output, &invalid),
            Err("account_workspace_unavailable")
        );
    }
    for (request, expected) in [
        (
            serde_json::json!({"operation":"presence","platform":null}),
            json!({"sequence":2,"status":"presence","listing":serde_json::from_str::<Value>(DEVICE_LISTING).unwrap()}),
        ),
        (
            serde_json::json!({"operation":"open","sha256":"01".repeat(32)}),
            serde_json::json!({"sequence":3,"status":"rejected","code":"account_workspace_unavailable"}),
        ),
        (
            json!({"operation":"connection","request":{"action":"status"}}),
            json!({"sequence":4,"status":"device_connection","connection":null}),
        ),
    ] {
        let reply = session
            .workspace(&mut input, &mut output, &request)
            .map_err(io::Error::other)?;
        assert_eq!(reply, expected);
    }
    if !administrator {
        let profile = session
            .profile(&mut input, &mut output)
            .map_err(io::Error::other)?;
        assert_eq!(profile.nickname.as_str(), "Member");
        assert_eq!(
            profile.mailbox.as_deref().map(String::as_str),
            Some("member@example.test")
        );
        let pixels = profile.pixels.unwrap();
        assert_eq!(pixels.len(), avatar::FRAME_BYTES);
        assert_eq!(&pixels[..2], &[0, 40]);
        assert!(
            session
                .set_nickname(&mut input, &mut output, "New")
                .unwrap()
        );
        assert_eq!(
            session.set_avatar(&mut input, &mut output, pixels).unwrap(),
            Some(false)
        );
        assert!(
            session
                .withdraw_avatar(&mut input, &mut output, &"08".repeat(16))
                .unwrap()
        );
        assert_eq!(
            session
                .announcement(&mut input, &mut output, &announcement::Poll::default())
                .unwrap(),
            announcement_fixture()
        );
        assert!(
            !session
                .replace_password(&mut input, &mut output, PASSWORD, "new-Passphrase")
                .unwrap()
        );
    }
    session
        .logout(&mut input, &mut output)
        .map_err(io::Error::other)?;
    assert!(session.check(&mut input, &mut output).is_err());
    // Keep the trusted input owner alive through the final delivery check.
    assert_eq!(output.read(&mut [0; 1])?, 0);
    Ok(())
}

fn authenticate_subject(
    session: &mut rustls::StreamOwned<rustls::ServerConnection, std::net::TcpStream>,
    scope: &str,
    verify: impl FnOnce(&[u8]),
    identity: impl FnOnce(&password::UserSelection) -> Result<Vec<u8>, &'static str>,
) -> io::Result<password::UserSelection> {
    let mut preface = b"EkdysPeer\x01".to_vec();
    preface.push(scope.len() as u8);
    preface.extend_from_slice(scope.as_bytes());
    let mut offered = vec![0; preface.len()];
    session.read_exact(&mut offered)?;
    assert_eq!(offered, preface);
    session.write_all(&preface)?;
    session.flush()?;
    let selected = password::UserSelection::parse(&read_peer_frame(session)?).unwrap();
    assert_eq!(selected.instance, INSTANCE);
    assert_eq!(selected.deployment, DEPLOYMENT);
    assert_eq!(selected.user, [7; 16]);
    let binding = session
        .conn
        .export_keying_material([0; 32], b"EXPORTER-Ekdys-account-session-v1", None)
        .unwrap();
    send_peer_frame(session, &password::challenge(&selected, &binding).unwrap())?;
    verify(&read_peer_frame(session)?);
    send_peer_frame(session, &identity(&selected).unwrap())?;
    Ok(selected)
}

fn read_peer_frame(input: &mut impl Read) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut length = [0; 4];
    input.read_exact(&mut length)?;
    let size = u32::from_be_bytes(length) as usize;
    assert!((1..=4096).contains(&size));
    let mut body = Zeroizing::new(vec![0; size]);
    input.read_exact(&mut body)?;
    Ok(body)
}

fn send_peer_frame(output: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    output.write_all(&(bytes.len() as u32).to_be_bytes())?;
    output.write_all(bytes)?;
    output.flush()
}
