//! Real local CLI lifecycle; synthetic mail proof, private credentials and keys.
use super::*;
use ekdys_server::accounts::{
    mail::{MailControl, MailMessage, MailTransport, SubmissionError, VerificationMailer},
    users::{UserDirectory, UserDirectoryKey},
    verification::EmailChallenges,
};
use std::{
    io::{BufRead, BufReader},
    sync::{Arc, Mutex, atomic::AtomicBool},
};
use zeroize::Zeroizing;
#[path = "devices/remote.rs"]
pub(crate) mod remote;

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn separate_cli_processes_share_persistent_password_attempts_and_reject_ninth() {
    let directory = Directory::new();
    let current = fixture(&directory);
    let original = fs::read(directory.path()).unwrap();
    let password = current["password"].as_str().unwrap();
    for _ in 0..8 {
        let (child, mut reader) = start(&directory, &current, None);
        assert_eq!(line(&mut reader)["id"], current["id"]);
        reader.get_mut().write_all(&[2]).unwrap();
        assert!(finish(child, reader, password).status.success());
    }
    let (child, reader) = start(&directory, &current, None);
    let out = finish(child, reader, password);
    assert_eq!(out.stderr, b"user_login_rate_limited\n");
    assert!(!out.status.success() && out.stdout.is_empty());
    assert_eq!(fs::read(directory.path()).unwrap(), original);
}

struct Capture(Arc<Mutex<Zeroizing<String>>>);
impl MailTransport for Capture {
    fn challenge_limits(
        &self,
    ) -> Result<ekdys_server::accounts::mail::configuration::MailLimits, &'static str> {
        Ok(ekdys_server::accounts::mail::configuration::MailLimits::default())
    }
    // This synthetic adapter opts into challenge tests only. Production uses
    // the selected configuration's encrypted ledger, tested separately.
    fn verification_mailbox(
        &self,
        _: &[u8; 32],
        _: &str,
        control: &MailControl<'_>,
    ) -> Result<Zeroizing<[u8; 32]>, &'static str> {
        control.check().map_err(|_| "synthetic_control")?;
        Ok(Zeroizing::new([1; 32]))
    }
    fn reserve_verification(
        &self,
        _: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        control.check().map_err(|_| "synthetic_control")
    }

    fn submit(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), SubmissionError> {
        control.check().unwrap();
        *self.0.lock().unwrap() = Zeroizing::new(
            message
                .text()
                .strip_prefix("邮箱注册验证码：")
                .unwrap()
                .split_once('\n')
                .unwrap()
                .0
                .into(),
        );
        Ok(())
    }
}
pub(crate) const FIXTURE_MAILBOX: &str = "cli-device@example.test";

pub(crate) fn fixture(directory: &Directory) -> serde_json::Value {
    fixture_with_mailbox(directory, FIXTURE_MAILBOX)
}

pub(crate) fn fixture_with_mailbox(directory: &Directory, mailbox: &str) -> serde_json::Value {
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(30), &cancelled);
    let mut owner = UserDirectory::prepare_initialization(
        &directory.path(),
        &"a".repeat(64),
        UserDirectoryKey::new(Zeroizing::new([7; 32])).unwrap(),
        &control,
    )
    .unwrap()
    .commit()
    .unwrap();
    activate_fixture(&mut owner, mailbox, &control)
}

pub(crate) fn activate_fixture(
    owner: &mut UserDirectory,
    email: &str,
    control: &MailControl<'_>,
) -> serde_json::Value {
    let code = Arc::new(Mutex::new(Zeroizing::new(String::new())));
    let mailer = VerificationMailer::with_transport(Capture(code.clone()));
    let mut challenges = EmailChallenges::new(&"a".repeat(64)).unwrap();
    let issued = challenges
        .issue(Zeroizing::new(email.into()), &mailer, control)
        .unwrap();
    assert!(issued.submission.is_ok());
    let verified = challenges
        .verify(
            issued.id,
            Zeroizing::new(email.into()),
            code.lock().unwrap().clone(),
            control,
        )
        .unwrap();
    let user = owner
        .prepare_activation(verified, control)
        .unwrap()
        .commit()
        .unwrap();
    let mut bytes = Zeroizing::new(Vec::new());
    user.deliver_credentials(&mut *bytes).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}
pub(super) fn line(reader: &mut BufReader<UnixStream>) -> serde_json::Value {
    let mut bytes = Vec::new();
    Read::by_ref(reader)
        .take(2049)
        .read_until(b'\n', &mut bytes)
        .unwrap();
    assert!(!bytes.is_empty() && bytes.len() <= 2048);
    serde_json::from_slice(&bytes).unwrap()
}
pub(super) fn start(
    directory: &Directory,
    current: &serde_json::Value,
    generation: Option<u64>,
) -> (ChildOwner, BufReader<UnixStream>) {
    let (mut receiver, input) = crate::supervision::private_channel();
    receiver
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg(if generation.is_some() {
            "--login-device"
        } else {
            "--login-user"
        })
        .arg(directory.path())
        .arg("a".repeat(64))
        .arg(current["recordHash"].as_str().unwrap())
        .arg(current["id"].as_str().unwrap());
    if let Some(generation) = generation {
        command.arg(generation.to_string()).arg(public_key());
    }
    command.stdin(Stdio::from(OwnedFd::from(input)));
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    receiver.write_all(&[7; 32]).unwrap();
    if generation.is_none() {
        receiver
            .write_all(current["password"].as_str().unwrap().as_bytes())
            .unwrap();
    }
    (child, BufReader::new(receiver))
}
pub(super) fn finish(
    child: ChildOwner,
    mut reader: BufReader<UnixStream>,
    password: &str,
) -> Output {
    let mut rest = Vec::new();
    Read::by_ref(&mut reader)
        .take(4097)
        .read_to_end(&mut rest)
        .unwrap();
    assert!(rest.is_empty());
    let (output, timed_out) = child.finish(Duration::from_secs(17)).unwrap();
    assert!(!timed_out);
    for text in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(text).contains(password));
        assert!(!String::from_utf8_lossy(text).contains("cli-device@example.test"));
    }
    output
}
fn accept(
    child: ChildOwner,
    mut reader: BufReader<UnixStream>,
    current: &mut serde_json::Value,
    generation: u64,
) {
    let proposal = line(&mut reader);
    assert_eq!(proposal["deviceGeneration"], generation.to_string());
    reader
        .get_mut()
        .write_all(&decode_hex(proposal["recordHash"].as_str().unwrap()))
        .unwrap();
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    let receipt = line(&mut reader);
    assert_eq!(receipt["recordHash"], proposal["recordHash"]);
    assert_eq!(receipt["revision"], proposal["revision"]);
    let output = finish(child, reader, current["password"].as_str().unwrap());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        output.stdout,
        format!(
            "user_logged_in\nuser_devices_changed {}\n",
            receipt["recordHash"].as_str().unwrap()
        )
        .as_bytes()
    );
    current["recordHash"] = receipt["recordHash"].clone();
}
#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn ordinary_device_cli_enroll_login_revoke_reenroll_and_reject_without_secret_output() {
    let directory = Directory::new();
    let mut current = fixture(&directory);
    for generation in [1_u64, 2] {
        enroll_cli(&directory, &mut current, generation);
        let domain = b"Ekdys ordinary account device\0\x01";
        let (child, mut reader) = start(&directory, &current, Some(generation));
        let challenge = line(&mut reader);
        let message = decode_hex(challenge["message"].as_str().unwrap());
        assert_eq!(message[domain.len()], 2);
        reader
            .get_mut()
            .write_all(signer().sign(&message).as_ref())
            .unwrap();
        let identity = line(&mut reader);
        assert_eq!(identity["id"], current["id"]);
        assert!(identity.get("password").is_none());
        reader.get_mut().write_all(&[1, 2]).unwrap();
        assert_eq!(line(&mut reader), identity);
        let out = finish(child, reader, current["password"].as_str().unwrap());
        assert!(out.status.success());
        assert_eq!(out.stdout, b"user_logged_in\nuser_logged_out\n");
        let (child, mut reader) = start(&directory, &current, None);
        let _ = line(&mut reader);
        reader.get_mut().write_all(&[4]).unwrap();
        reader
            .get_mut()
            .write_all(&generation.to_be_bytes())
            .unwrap();
        accept(child, reader, &mut current, generation);
        // Revoked generation does not even issue a signing challenge.
        let (child, reader) = start(&directory, &current, Some(generation));
        let out = finish(child, reader, current["password"].as_str().unwrap());
        assert!(!out.status.success());
        assert_eq!(out.stderr, b"account_unauthorized\n");
        assert!(out.stdout.is_empty());
    }
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn ordinary_device_cli_rejects_bad_proof_device_management_and_recovers_unknown_delivery() {
    let directory = Directory::new();
    let mut current = fixture(&directory);
    let original = fs::read(directory.path()).unwrap();
    // A bad enrollment proof writes no candidate and leaves the selected file intact.
    let (child, mut reader) = start(&directory, &current, None);
    assert_eq!(line(&mut reader)["role"], "user");
    reader.get_mut().write_all(&[3]).unwrap();
    reader
        .get_mut()
        .write_all(signer().public_key().as_ref())
        .unwrap();
    let _ = line(&mut reader);
    reader.get_mut().write_all(&[0; 64]).unwrap();
    let out = finish(child, reader, current["password"].as_str().unwrap());
    assert!(!out.status.success());
    assert_eq!(out.stderr, b"account_unauthorized\n");
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    enroll_cli(&directory, &mut current, 1);
    let generation = 1_u64;
    let before = fs::read(directory.path()).unwrap();
    let (child, mut reader) = start(&directory, &current, Some(generation));
    let challenge = line(&mut reader);
    reader
        .get_mut()
        .write_all(
            signer()
                .sign(&decode_hex(challenge["message"].as_str().unwrap()))
                .as_ref(),
        )
        .unwrap();
    let _ = line(&mut reader);
    reader.get_mut().write_all(&[4]).unwrap();
    reader
        .get_mut()
        .write_all(&generation.to_be_bytes())
        .unwrap();
    let out = finish(child, reader, current["password"].as_str().unwrap());
    assert!(!out.status.success());
    assert_eq!(out.stderr, b"user_device_password_required\n");
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    let (child, mut reader) = start(&directory, &current, None);
    let _ = line(&mut reader);
    reader.get_mut().write_all(&[4]).unwrap();
    reader
        .get_mut()
        .write_all(&generation.to_be_bytes())
        .unwrap();
    accept(child, reader, &mut current, generation);
    // Invalid confirmation ends the password channel and preserves the original file.
    let original = fs::read(directory.path()).unwrap();
    let (child, mut reader) = start(&directory, &current, None);
    let _ = line(&mut reader);
    reader.get_mut().write_all(&[3]).unwrap();
    reader
        .get_mut()
        .write_all(signer().public_key().as_ref())
        .unwrap();
    let challenge = line(&mut reader);
    reader
        .get_mut()
        .write_all(
            signer()
                .sign(&decode_hex(challenge["message"].as_str().unwrap()))
                .as_ref(),
        )
        .unwrap();
    let _ = line(&mut reader);
    reader.get_mut().write_all(&[0; 32]).unwrap();
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    let out = finish(child, reader, current["password"].as_str().unwrap());
    assert!(!out.status.success());
    assert_eq!(out.stderr, b"user_directory_confirmation\n");
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    // Commit succeeds but result delivery fails: retain unknown and reconcile
    // only the independently saved candidate, never replay the enrollment.
    let (child, mut reader) = start(&directory, &current, None);
    let _ = line(&mut reader);
    reader.get_mut().write_all(&[3]).unwrap();
    reader
        .get_mut()
        .write_all(signer().public_key().as_ref())
        .unwrap();
    let challenge = line(&mut reader);
    reader
        .get_mut()
        .write_all(
            signer()
                .sign(&decode_hex(challenge["message"].as_str().unwrap()))
                .as_ref(),
        )
        .unwrap();
    let proposal = line(&mut reader);
    reader.get_mut().shutdown(Shutdown::Read).unwrap();
    reader
        .get_mut()
        .write_all(&decode_hex(proposal["recordHash"].as_str().unwrap()))
        .unwrap();
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    let (out, timed_out) = child.finish(Duration::from_secs(17)).unwrap();
    assert!(!timed_out && !out.status.success());
    assert_eq!(out.stderr, b"user_activation_unknown\n");
    assert_eq!(
        configuration_hash(&fs::read_to_string(directory.path()).unwrap()),
        proposal["recordHash"]
    );
    current["recordHash"] = proposal["recordHash"].clone();
    let (child, mut reader) = start(&directory, &current, Some(2));
    let challenge = line(&mut reader);
    reader
        .get_mut()
        .write_all(
            signer()
                .sign(&decode_hex(challenge["message"].as_str().unwrap()))
                .as_ref(),
        )
        .unwrap();
    assert_eq!(line(&mut reader)["id"], current["id"]);
    reader.get_mut().write_all(&[2]).unwrap();
    assert!(
        finish(child, reader, current["password"].as_str().unwrap())
            .status
            .success()
    );
}

pub(super) fn enroll_cli(directory: &Directory, current: &mut serde_json::Value, generation: u64) {
    let (child, mut reader) = start(directory, current, None);
    assert_eq!(line(&mut reader)["id"], current["id"]);
    reader.get_mut().write_all(&[3]).unwrap();
    reader
        .get_mut()
        .write_all(signer().public_key().as_ref())
        .unwrap();
    let challenge = line(&mut reader);
    let message = decode_hex(challenge["message"].as_str().unwrap());
    let domain = b"Ekdys ordinary account device\0\x01";
    assert!(message.starts_with(domain));
    assert_eq!(message[domain.len()], 1);
    assert_eq!(&message[domain.len() + 1..domain.len() + 33], &[0xaa; 32]);
    assert_eq!(
        &message[domain.len() + 33..domain.len() + 49],
        decode_hex(
            current["id"]
                .as_str()
                .unwrap()
                .strip_prefix("user:")
                .unwrap()
        )
    );
    assert_eq!(
        &message[domain.len() + 49..domain.len() + 57],
        &generation.to_be_bytes()
    );
    reader
        .get_mut()
        .write_all(signer().sign(&message).as_ref())
        .unwrap();
    accept(child, reader, current, generation);
}
