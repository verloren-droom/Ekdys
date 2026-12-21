//! Actual local CLI flow, using the existing bounded child supervisor.
use super::*;
#[path = "accounts/devices.rs"]
pub(crate) mod devices;
#[path = "accounts/mail_configuration.rs"]
pub(super) mod mail_configuration;
#[path = "accounts/management.rs"]
mod management;
#[path = "accounts/rotation.rs"]
mod rotation;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::{
    io::Read,
    net::Shutdown,
    os::{fd::OwnedFd, unix::net::UnixStream},
};

fn terminal_driver(module: &str) -> Command {
    let mut command = Command::new("python3");
    command
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(["-W", "error::ResourceWarning", "-m", module]);
    command
}

pub(super) struct Directory(PathBuf);
impl Directory {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ekdys-admin-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    pub(super) fn path(&self) -> PathBuf {
        self.0.join("accounts.enc")
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn signer() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap()
}
fn public_key() -> String {
    hex(signer().public_key().as_ref())
}
fn enrollment_input(input: &[u8], deployment: &str) -> Vec<u8> {
    let mut message = b"Ekdys administrator recovery enrollment\0\x01".to_vec();
    message.extend_from_slice(&decode_hex(deployment));
    message.extend_from_slice(signer().public_key().as_ref());
    let mut input = input.to_vec();
    input.extend_from_slice(signer().sign(&message).as_ref());
    input
}
fn decode_hex(value: &str) -> Vec<u8> {
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|bytes| u8::from_str_radix(std::str::from_utf8(bytes).unwrap(), 16).unwrap())
        .collect()
}

fn invoke(
    directory: &Directory,
    deployment: &str,
    hash: Option<&str>,
    input: &[u8],
    disconnect: bool,
) -> (Output, Vec<u8>) {
    let (mut receiver, child_input) = crate::supervision::private_channel();
    receiver
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg(if hash.is_some() {
            "--check-admin"
        } else {
            "--initialize-admin"
        })
        .arg(directory.path())
        .arg(deployment)
        .arg(hash.map(str::to_owned).unwrap_or_else(public_key))
        .stdin(Stdio::from(OwnedFd::from(child_input)));
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let initialized_input;
    let input = if hash.is_none() {
        initialized_input = enrollment_input(input, deployment);
        initialized_input.as_slice()
    } else {
        input
    };
    receiver.write_all(input).unwrap();
    receiver.shutdown(Shutdown::Write).unwrap();
    let mut response = Vec::new();
    if disconnect {
        receiver.shutdown(Shutdown::Read).unwrap();
        // Keep peer credentials verifiable until the real writer has
        // published. This models lost delivery after initialization, rather
        // than rejecting an already disconnected channel at startup.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !directory.path().try_exists().unwrap() {
            assert!(Instant::now() < deadline, "administrator was not published");
            thread::sleep(Duration::from_millis(1));
        }
    } else {
        Read::by_ref(&mut receiver)
            .take(1025)
            .read_to_end(&mut response)
            .unwrap();
    }
    // A lost-delivery case must actually release the receiving endpoint before
    // joining the child. Darwin can keep POLLOUT silent after SHUT_RD while
    // this descriptor stays open, making the harness consume the full command
    // deadline instead of observing the intended disconnected controller.
    drop(receiver);
    let (output, timed_out) = child.finish(Duration::from_secs(17)).unwrap();
    assert!(!timed_out);
    assert!(response.len() <= 1024);
    (output, response)
}

#[test]
fn admin_cli_initializes_once_reopens_verifies_and_refuses_invalid_input_without_secret_output() {
    let directory = Directory::new();
    let deployment = "a".repeat(64);
    let (initialized, delivery) = invoke(&directory, &deployment, None, &[13; 32], false);
    assert!(
        initialized.status.success(),
        "{}",
        String::from_utf8_lossy(&initialized.stderr)
    );
    let delivery: serde_json::Value = serde_json::from_slice(&delivery).unwrap();
    let password = delivery["password"].as_str().unwrap();
    let hash = delivery["recordHash"].as_str().unwrap();
    let id = delivery["id"].as_str().unwrap();
    assert_eq!(delivery["name"], "admin");
    assert_eq!(
        initialized.stdout,
        format!("admin_initialized {hash}\n").as_bytes()
    );
    assert!(!String::from_utf8_lossy(&initialized.stdout).contains(password));
    assert!(initialized.stderr.is_empty());
    let original = fs::read(directory.path()).unwrap();
    assert_eq!(original.len(), 352);
    assert!(!String::from_utf8_lossy(&original).contains(password));
    let mut input = vec![13; 32];
    input.extend_from_slice(password.as_bytes());
    let (verified, receipt) = invoke(&directory, &deployment, Some(hash), &input, false);
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
    assert_eq!(verified.stdout, format!("admin_verified {id}\n").as_bytes());
    assert!(
        serde_json::from_slice::<serde_json::Value>(&receipt)
            .unwrap()
            .get("password")
            .is_none()
    );
    let mut wrong_password = input.clone();
    wrong_password[32] = b'!';
    let mut wrong_key = input.clone();
    wrong_key[0] ^= 1;
    let (wrong, _) = invoke(&directory, &deployment, Some(hash), &wrong_password, false);
    assert_eq!(wrong.stderr, b"account_unauthorized\n");
    let (wrong, _) = invoke(&directory, &deployment, Some(hash), &wrong_key, false);
    assert_eq!(wrong.stderr, b"account_integrity\n");
    let (wrong, _) = invoke(&directory, &"b".repeat(64), Some(hash), &input, false);
    assert_eq!(wrong.stderr, b"account_integrity\n");
    let (wrong, _) = invoke(
        &directory,
        &deployment,
        Some(&"0".repeat(64)),
        &input,
        false,
    );
    assert_eq!(wrong.stderr, b"account_hash_mismatch\n");
    let (duplicate, _) = invoke(&directory, &deployment, None, &[13; 32], false);
    assert_eq!(duplicate.stderr, b"account_exists\n");
    let (trailing, _) = invoke(&directory, &deployment, None, &[13; 33], false);
    assert_eq!(trailing.stderr, b"account_input_invalid\n");
    let (short, _) = invoke(&directory, &deployment, None, &[13; 31], false);
    assert_eq!(short.stderr, b"account_input_invalid\n");
    let (restored, _) = invoke(&directory, &deployment, Some(hash), &input, false);
    assert!(restored.status.success());
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);

    let lost = Directory::new();
    let (unknown, _) = invoke(&lost, &deployment, None, &[13; 32], true);
    assert!(!unknown.status.success());
    assert_eq!(unknown.stderr, b"account_delivery_unknown\n");
    assert!(unknown.stdout.is_empty());
    let saved = fs::read(lost.path()).unwrap();
    let (duplicate, _) = invoke(&lost, &deployment, None, &[13; 32], false);
    assert_eq!(duplicate.stderr, b"account_exists\n");
    assert_eq!(fs::read(lost.path()).unwrap(), saved);

    let fifo = Directory::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--initialize-admin")
        .arg(fifo.path())
        .arg(&deployment)
        .arg(public_key())
        .stdin(Stdio::piped());
    let mut child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    drop(child.take_stdin());
    let (refused, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
    assert!(!timed_out);
    assert_eq!(refused.stderr, b"account_channel_required\n");
    assert!(!fifo.path().exists());
}

fn change_cli(
    directory: &Directory,
    mode: &str,
    current: &serde_json::Value,
    input: &[u8],
    approve: impl FnOnce(&serde_json::Value) -> Vec<u8>,
) -> (Output, serde_json::Value, Vec<u8>) {
    change_cli_with_key(directory, mode, None, current, input, approve)
}

fn change_cli_with_key(
    directory: &Directory,
    mode: &str,
    replacement: Option<&str>,
    current: &serde_json::Value,
    input: &[u8],
    approve: impl FnOnce(&serde_json::Value) -> Vec<u8>,
) -> (Output, serde_json::Value, Vec<u8>) {
    use std::io::{BufRead, BufReader};
    let (mut receiver, child_input) = crate::supervision::private_channel();
    receiver
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg(mode)
        .arg(directory.path())
        .arg("a".repeat(64))
        .arg(current["recordHash"].as_str().unwrap())
        .stdin(Stdio::from(OwnedFd::from(child_input)));
    if let Some(replacement) = replacement.filter(|_| mode != "--login-admin") {
        command.arg(replacement);
    }
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    receiver.write_all(input).unwrap();
    let mut reader = BufReader::new(&mut receiver);
    if mode == "--login-admin" {
        let mut identity = Vec::new();
        reader.read_until(b'\n', &mut identity).unwrap();
        assert!(identity.len() <= 1024);
        let identity: serde_json::Value = serde_json::from_slice(&identity).unwrap();
        assert_eq!(identity["id"], current["id"]);
        assert!(identity.get("password").is_none());
        reader.get_mut().write_all(&[4]).unwrap();
        reader
            .get_mut()
            .write_all(replacement.unwrap().as_bytes())
            .unwrap();
    }
    let mut proposal = Vec::new();
    reader.read_until(b'\n', &mut proposal).unwrap();
    assert!(proposal.len() <= 1024);
    let proposal: serde_json::Value = serde_json::from_slice(&proposal).unwrap();
    reader.get_mut().write_all(&approve(&proposal)).unwrap();
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    let mut receipt = Vec::new();
    Read::by_ref(&mut reader)
        .take(1025)
        .read_to_end(&mut receipt)
        .unwrap();
    assert!(receipt.len() <= 1024);
    drop(reader);
    let (output, timed_out) = child.finish(Duration::from_secs(17)).unwrap();
    assert!(!timed_out);
    (output, proposal, receipt)
}

#[test]
fn admin_cli_rotates_and_recovers_only_after_delivery_and_independent_confirmation() {
    let directory = Directory::new();
    let (output, original) = invoke(&directory, &"a".repeat(64), None, &[13; 32], false);
    assert!(output.status.success());
    let original: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let before = fs::read(directory.path()).unwrap();
    let mut old_input = vec![13; 32];
    old_input.extend_from_slice(original["password"].as_str().unwrap().as_bytes());
    let (aborted, _, _) = change_cli(&directory, "--rotate-admin", &original, &old_input, |_| {
        Vec::new()
    });
    assert_eq!(aborted.stderr, b"account_input_invalid\n");
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    let (rotated, proposal, receipt) = change_cli(
        &directory,
        "--rotate-admin",
        &original,
        &old_input,
        |proposal| decode_hex(proposal["recordHash"].as_str().unwrap()),
    );
    assert!(
        rotated.status.success(),
        "{}",
        String::from_utf8_lossy(&rotated.stderr)
    );
    assert_eq!(proposal["id"], original["id"]);
    assert_eq!(proposal["credentialRevision"], 2);
    let receipt: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
    assert!(receipt.get("password").is_none());
    assert_eq!(receipt["recordHash"], proposal["recordHash"]);
    assert_eq!(
        rotated.stdout,
        format!(
            "admin_credentials_changed {}\n",
            proposal["recordHash"].as_str().unwrap()
        )
        .as_bytes()
    );
    assert!(
        !String::from_utf8_lossy(&rotated.stdout).contains(proposal["password"].as_str().unwrap())
    );
    let (old, _) = invoke(
        &directory,
        &"a".repeat(64),
        proposal["recordHash"].as_str(),
        &old_input,
        false,
    );
    assert_eq!(old.stderr, b"account_unauthorized\n");
    let rotated_file = fs::read(directory.path()).unwrap();
    let (rejected, _, _) = change_cli(&directory, "--recover-admin", &proposal, &[13; 32], |p| {
        let mut ack = decode_hex(p["recordHash"].as_str().unwrap());
        ack.extend_from_slice(&[0; 64]);
        ack
    });
    assert_eq!(rejected.stderr, b"account_recovery_unauthorized\n");
    assert_eq!(fs::read(directory.path()).unwrap(), rotated_file);
    let (recovered, recovered_proposal, _) =
        change_cli(&directory, "--recover-admin", &proposal, &[13; 32], |p| {
            let message = decode_hex(p["recoveryMessage"].as_str().unwrap());
            // The real signer must obtain current deployment/selection independently.
            let domain = b"Ekdys administrator credential recovery\0\x01";
            assert_eq!(&message[..domain.len()], domain);
            assert_eq!(&message[domain.len()..domain.len() + 32], &[0xaa; 32]);
            assert_eq!(
                &message[domain.len() + 32..domain.len() + 64],
                decode_hex(proposal["recordHash"].as_str().unwrap())
            );
            let mut ack = decode_hex(p["recordHash"].as_str().unwrap());
            assert_eq!(&message[domain.len() + 64..], ack);
            ack.extend_from_slice(signer().sign(&message).as_ref());
            ack
        });
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    assert_eq!(recovered_proposal["id"], original["id"]);
    assert_eq!(recovered_proposal["credentialRevision"], 3);
    let mut input = vec![13; 32];
    input.extend_from_slice(recovered_proposal["password"].as_str().unwrap().as_bytes());
    let (verified, _) = invoke(
        &directory,
        &"a".repeat(64),
        recovered_proposal["recordHash"].as_str(),
        &input,
        false,
    );
    assert!(verified.status.success());
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
}

fn login_cli(
    directory: &Directory,
    current: &serde_json::Value,
) -> (
    ChildOwner,
    std::io::BufReader<UnixStream>,
    serde_json::Value,
) {
    use std::io::BufRead;
    let (mut receiver, input) = crate::supervision::private_channel();
    receiver
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--login-admin")
        .arg(directory.path())
        .arg("a".repeat(64))
        .arg(current["recordHash"].as_str().unwrap())
        .stdin(Stdio::from(OwnedFd::from(input)));
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    receiver.write_all(&[13; 32]).unwrap();
    receiver
        .write_all(current["password"].as_str().unwrap().as_bytes())
        .unwrap();
    let mut reader = std::io::BufReader::new(receiver);
    let mut receipt = Vec::new();
    reader.read_until(b'\n', &mut receipt).unwrap();
    assert!(receipt.len() <= 1024);
    let receipt: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
    assert!(receipt.get("password").is_none());
    assert_eq!(receipt["id"], current["id"]);
    (child, reader, receipt)
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "run this additional account journey separately with --ignored; original storage plan keeps its 240s budget"
)]
fn local_admin_session_bounds_queries_reauthenticates_rotation_and_rejects_stale_state() {
    use std::io::BufRead;
    let directory = Directory::new();
    let (output, original) = invoke(&directory, &"a".repeat(64), None, &[13; 32], false);
    assert!(output.status.success());
    let original: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let (child, mut reader, receipt) = login_cli(&directory, &original);
    // The first identity query and the subsequent 31 share one login and cap.
    reader.get_mut().write_all(&[1]).unwrap();
    let mut whoami = Vec::new();
    reader.read_until(b'\n', &mut whoami).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&whoami).unwrap(),
        receipt
    );
    reader.get_mut().write_all(&[1; 32]).unwrap();
    let mut remaining = Vec::new();
    Read::by_ref(&mut reader)
        .take(16_385)
        .read_to_end(&mut remaining)
        .or_else(|error| match error.kind() {
            // Linux AF_UNIX resets when the bounded command owner closes
            // with our deliberately excessive input still unread.
            io::ErrorKind::ConnectionReset => Ok(remaining.len()),
            _ => Err(error),
        })
        .unwrap();
    assert!(remaining.len() <= 16_384);
    assert_eq!(
        remaining
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .count(),
        31
    );
    let (out, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
    assert!(!timed_out && out.status.success());
    assert_eq!(out.stdout, b"admin_logged_in\nadmin_logged_out\n");
    assert!(out.stderr.is_empty());
    let (child, mut reader, _) = login_cli(&directory, &original);
    let mut input = vec![13; 32];
    input.extend_from_slice(original["password"].as_str().unwrap().as_bytes());
    let (changed, current, _) = change_cli(&directory, "--rotate-admin", &original, &input, |p| {
        decode_hex(p["recordHash"].as_str().unwrap())
    });
    assert!(changed.status.success());
    let before = fs::read(directory.path()).unwrap();
    reader.get_mut().write_all(&[1]).unwrap();
    let mut remaining = Vec::new();
    Read::by_ref(&mut reader)
        .take(1025)
        .read_to_end(&mut remaining)
        .unwrap();
    assert!(remaining.is_empty());
    let (out, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
    assert!(!timed_out && !out.status.success());
    assert_eq!(out.stderr, b"account_session_revoked\n");
    assert_eq!(out.stdout, b"admin_logged_in\n");
    // Continue the same record: failed sensitive reauthentication preserves it.
    let (child, mut reader, _) = login_cli(&directory, &current);
    reader.get_mut().write_all(&[3]).unwrap();
    reader.get_mut().write_all(&[b'!'; 64]).unwrap();
    let mut remaining = Vec::new();
    Read::by_ref(&mut reader)
        .take(1025)
        .read_to_end(&mut remaining)
        .unwrap();
    let (out, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
    assert!(!timed_out && !out.status.success());
    assert_eq!(out.stderr, b"account_unauthorized\n");
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    let (child, mut reader, _) = login_cli(&directory, &current);
    reader.get_mut().write_all(&[3]).unwrap();
    reader
        .get_mut()
        .write_all(current["password"].as_str().unwrap().as_bytes())
        .unwrap();
    let mut proposal = Vec::new();
    reader.read_until(b'\n', &mut proposal).unwrap();
    assert!(proposal.len() <= 1024);
    let proposal: serde_json::Value = serde_json::from_slice(&proposal).unwrap();
    assert_eq!(proposal["credentialRevision"], 3);
    reader
        .get_mut()
        .write_all(&decode_hex(proposal["recordHash"].as_str().unwrap()))
        .unwrap();
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    let mut remaining = Vec::new();
    Read::by_ref(&mut reader)
        .take(1025)
        .read_to_end(&mut remaining)
        .unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&remaining).unwrap();
    assert_eq!(receipt["recordHash"], proposal["recordHash"]);
    assert!(receipt.get("password").is_none());
    let (out, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
    assert!(
        !timed_out && out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.stdout,
        format!(
            "admin_logged_in\nadmin_credentials_changed {}\n",
            proposal["recordHash"].as_str().unwrap()
        )
        .as_bytes()
    );
    let (child, mut reader, _) = login_cli(&directory, &proposal);
    reader.get_mut().write_all(&[2, 1]).unwrap();
    let mut remaining = Vec::new();
    Read::by_ref(&mut reader)
        .take(1025)
        .read_to_end(&mut remaining)
        .or_else(|error| match error.kind() {
            io::ErrorKind::ConnectionReset => Ok(remaining.len()),
            _ => Err(error),
        })
        .unwrap();
    assert!(remaining.is_empty());
    let (out, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
    assert!(!timed_out && out.status.success());
    assert_eq!(out.stdout, b"admin_logged_in\nadmin_logged_out\n");
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; explicitly run accounts:: with --ignored after the original native storage plan"
)]
fn recovery_authority_cli_requires_both_signers_retires_old_session_then_recovers() {
    for use_session in [false, true] {
        recovery_authority_cli_journey(use_session);
    }
}

fn recovery_authority_cli_journey(use_session: bool) {
    let directory = Directory::new();
    let (initialized, original) = invoke(&directory, &"a".repeat(64), None, &[13; 32], false);
    assert!(initialized.status.success());
    let original: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let (old_session, mut reader, _) = login_cli(&directory, &original);
    let replacement = Ed25519KeyPair::from_seed_unchecked(&[19; 32]).unwrap();
    let replacement_key = hex(replacement.public_key().as_ref());
    let before = fs::read(directory.path()).unwrap();
    let mut input = vec![13; 32];
    if use_session {
        input.extend_from_slice(original["password"].as_str().unwrap().as_bytes());
    }
    let mut accepted = None;
    for scenario in 0..5 {
        let (output, proposal, receipt) = change_cli_with_key(
            &directory,
            if use_session {
                "--login-admin"
            } else {
                "--rotate-admin-recovery"
            },
            Some(&replacement_key),
            &original,
            &input,
            |proposal| {
                assert!(proposal["password"].is_null());
                assert_eq!(proposal["replacementRecoveryPublicKey"], replacement_key);
                assert_eq!(proposal["id"], original["id"]);
                assert_eq!(proposal["credentialRevision"], 2);
                let message = decode_hex(proposal["recoveryMessage"].as_str().unwrap());
                let mut expected =
                    b"Ekdys administrator recovery authority rotation\0\x01".to_vec();
                expected.extend_from_slice(&[0xaa; 32]);
                expected.extend_from_slice(&decode_hex(
                    original["id"]
                        .as_str()
                        .unwrap()
                        .strip_prefix("user:")
                        .unwrap(),
                ));
                expected.extend_from_slice(&decode_hex(original["recordHash"].as_str().unwrap()));
                expected.extend_from_slice(&decode_hex(proposal["recordHash"].as_str().unwrap()));
                expected.extend_from_slice(signer().public_key().as_ref());
                expected.extend_from_slice(replacement.public_key().as_ref());
                assert_eq!(message, expected);
                let old_signature = signer().sign(&message);
                let new_signature = replacement.sign(&message);
                let mut confirmation = decode_hex(proposal["recordHash"].as_str().unwrap());
                confirmation.extend_from_slice(if scenario == 0 {
                    &[0; 64]
                } else {
                    old_signature.as_ref()
                });
                if scenario != 2 {
                    confirmation.extend_from_slice(if scenario == 1 {
                        &[0; 64]
                    } else {
                        new_signature.as_ref()
                    });
                }
                if scenario == 3 {
                    confirmation.push(0);
                }
                confirmation
            },
        );
        if scenario < 4 {
            assert!(!output.status.success());
            assert_eq!(
                output.stderr,
                if scenario < 2 {
                    b"account_recovery_unauthorized\n".as_slice()
                } else {
                    b"account_input_invalid\n".as_slice()
                }
            );
            assert!(receipt.is_empty());
            assert_eq!(fs::read(directory.path()).unwrap(), before);
        } else {
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.stderr.is_empty());
            assert_eq!(
                output.stdout,
                format!(
                    "{}admin_credentials_changed {}\n",
                    if use_session { "admin_logged_in\n" } else { "" },
                    proposal["recordHash"].as_str().unwrap()
                )
                .as_bytes()
            );
            accepted = Some(proposal);
        }
        assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
    }
    let current = accepted.unwrap();
    reader.get_mut().write_all(&[1]).unwrap();
    let mut remaining = Vec::new();
    Read::by_ref(&mut reader)
        .take(1025)
        .read_to_end(&mut remaining)
        .unwrap();
    assert!(remaining.is_empty());
    let (out, timed_out) = old_session.finish(Duration::from_secs(5)).unwrap();
    assert!(!timed_out && !out.status.success());
    assert_eq!(out.stderr, b"account_session_revoked\n");
    let mut login_input = vec![13; 32];
    login_input.extend_from_slice(original["password"].as_str().unwrap().as_bytes());
    let (same_password, _) = invoke(
        &directory,
        &"a".repeat(64),
        current["recordHash"].as_str(),
        &login_input,
        false,
    );
    assert!(same_password.status.success());
    let selected = fs::read(directory.path()).unwrap();
    let (rejected, _, _) = change_cli(
        &directory,
        "--recover-admin",
        &current,
        &[13; 32],
        |proposal| {
            let mut ack = decode_hex(proposal["recordHash"].as_str().unwrap());
            ack.extend_from_slice(
                signer()
                    .sign(&decode_hex(proposal["recoveryMessage"].as_str().unwrap()))
                    .as_ref(),
            );
            ack
        },
    );
    assert_eq!(rejected.stderr, b"account_recovery_unauthorized\n");
    assert_eq!(fs::read(directory.path()).unwrap(), selected);
    let (recovered, proposal, _) = change_cli(
        &directory,
        "--recover-admin",
        &current,
        &[13; 32],
        |proposal| {
            let mut ack = decode_hex(proposal["recordHash"].as_str().unwrap());
            ack.extend_from_slice(
                replacement
                    .sign(&decode_hex(proposal["recoveryMessage"].as_str().unwrap()))
                    .as_ref(),
            );
            ack
        },
    );
    assert!(recovered.status.success());
    assert_eq!(proposal["credentialRevision"], 3);
    assert_eq!(proposal["id"], original["id"]);
    let mut input = vec![13; 32];
    input.extend_from_slice(proposal["password"].as_str().unwrap().as_bytes());
    let (verified, _) = invoke(
        &directory,
        &"a".repeat(64),
        proposal["recordHash"].as_str(),
        &input,
        false,
    );
    assert!(verified.status.success());
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
}
