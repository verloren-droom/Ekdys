//! One real CLI and pinned TLS journey through both platform custody paths.

use super::{DEPLOYMENT, INSTANCE, cli, profile, refused, serve};
use ekdys_cli::server_channel::LocalCipher;
use ekdys_core::encoding::encode_hex;
use ekdys_peer::account::{email, registration::Status};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener},
    process::{Child, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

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
                session.flush()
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

#[cfg(unix)]
fn channel(command: &mut std::process::Command) -> (impl Write + use<>, impl Read + use<>) {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    let (caller, child) = UnixStream::pair().unwrap();
    caller
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    caller
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    command.stdin(OwnedFd::from(child)).stdout(Stdio::piped());
    (caller.try_clone().unwrap(), caller)
}

#[cfg(windows)]
fn channel(command: &mut std::process::Command) -> (impl Write + use<>, impl Read + use<>) {
    let (input, writer) = ekdys_private::inherited_pipes::input_pipe().unwrap();
    let (output, reader) = ekdys_private::inherited_pipes::output_pipe().unwrap();
    command.stdin(input).stdout(output);
    (writer, reader)
}

fn finish(mut child: Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(10);
    let error = loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().unwrap(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => break io::Error::from(io::ErrorKind::TimedOut),
            Err(error) => break error,
        }
    };
    let _ = child.kill();
    child.wait().unwrap();
    panic!("registration child: {error}");
}
