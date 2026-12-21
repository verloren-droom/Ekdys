//! Actual administrator login and confirmed encrypted mail publication via CLI.
use super::*;
use std::io::{BufRead, BufReader};

pub(crate) const PAYLOAD: &[u8] = br#"{"smtp":{"version":1,"host":"smtp.example.test","address":"8.8.8.8","port":465},"mailbox":"sender@example.test","authorization":"synthetic-app-password"}"#;

pub(crate) fn configure(
    admin: &Directory,
    current: &serde_json::Value,
    settings: &Directory,
    expected: &str,
    password: &str,
    payload: &[u8],
    approve: bool,
) -> (Output, String) {
    configure_with_keys(
        admin,
        current,
        settings,
        expected,
        (password, &[13; 32], &[21; 32]),
        payload,
        approve,
    )
}

pub(crate) fn configure_with_keys(
    admin: &Directory,
    current: &serde_json::Value,
    settings: &Directory,
    expected: &str,
    (password, admin_key, mail_key): (&str, &[u8; 32], &[u8; 32]),
    payload: &[u8],
    approve: bool,
) -> (Output, String) {
    let (receiver, input) = crate::supervision::private_channel();
    receiver
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--configure-mail")
        .arg(admin.path())
        .arg("a".repeat(64))
        .arg(current["recordHash"].as_str().unwrap())
        .arg(settings.path())
        .arg(expected)
        .arg(settings.0.join("roots.pem"))
        .stdin(Stdio::from(OwnedFd::from(input)));
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let mut stream = BufReader::new(receiver);
    stream.get_mut().write_all(admin_key).unwrap();
    stream.get_mut().write_all(password.as_bytes()).unwrap();
    stream.get_mut().write_all(mail_key).unwrap();
    stream
        .get_mut()
        .write_all(&(payload.len() as u32).to_be_bytes())
        .unwrap();
    stream.get_mut().write_all(payload).unwrap();
    let mut proposed = String::new();
    match stream.read_line(&mut proposed) {
        // Rejected authentication/configuration need not consume the queued
        // payload. Linux reports that close as reset instead of orderly EOF.
        Err(error) if proposed.is_empty() && error.kind() == io::ErrorKind::ConnectionReset => {}
        result => {
            result.unwrap();
        }
    }
    // Two public hashes plus revision and fixed labels; no secret payload.
    assert!(proposed.len() <= 192);
    let hash = if proposed.is_empty() {
        String::new()
    } else {
        let fields: Vec<_> = proposed.trim_end().split(' ').collect();
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[3].len(), if expected == "new" { 64 } else { 1 });
        assert_eq!(fields[0], "mail_configuration_prepared");
        assert_eq!(fields[1].len(), 64);
        assert!(fields[2].parse::<u64>().unwrap() > 0);
        let rejected = "0".repeat(64);
        stream
            .get_mut()
            .write_all(&decode_hex(if approve { fields[1] } else { &rejected }))
            .unwrap();
        fields[1].to_owned()
    };
    match stream.get_mut().shutdown(Shutdown::Write) {
        Err(error) if proposed.is_empty() && error.kind() == io::ErrorKind::NotConnected => {}
        result => result.unwrap(),
    }
    let mut receipt = String::new();
    match stream.read_to_string(&mut receipt) {
        Err(error)
            if proposed.is_empty()
                && receipt.is_empty()
                && error.kind() == io::ErrorKind::ConnectionReset => {}
        result => {
            result.unwrap();
        }
    }
    let (output, timed_out) = child.finish(Duration::from_secs(17)).unwrap();
    assert!(!timed_out);
    if output.status.success() {
        assert_eq!(receipt, format!("mail_configured {hash}\n"));
    }
    for secret in [password, "sender@example.test", "synthetic-app-password"] {
        assert!(!String::from_utf8_lossy(&output.stdout).contains(secret));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(secret));
    }
    (output, hash)
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn authenticated_mail_configuration_rejects_unsafe_fields_and_stale_confirmation_then_recovers() {
    let admin = Directory::new();
    let settings = Directory::new();
    let material = synthetic_tls(&settings.0);
    let start = material
        .windows(27)
        .position(|w| w == b"-----BEGIN CERTIFICATE-----")
        .unwrap();
    fs::write(settings.0.join("roots.pem"), &material[start..]).unwrap();
    let (initialized, delivery) = invoke(&admin, &"a".repeat(64), None, &[13; 32], false);
    assert!(initialized.status.success());
    let current: serde_json::Value = serde_json::from_slice(&delivery).unwrap();
    let password = current["password"].as_str().unwrap();
    for (candidate, payload, approve, error) in [
        (
            "0".repeat(64),
            PAYLOAD.to_vec(),
            true,
            "account_unauthorized\n",
        ),
        (
            password.into(),
            PAYLOAD.to_vec(),
            false,
            "mail_configuration_confirmation\n",
        ),
        (
            password.into(),
            String::from_utf8(PAYLOAD.to_vec())
                .unwrap()
                .replacen("\"version\":1", "\"version\":1,\"verifyTls\":false", 1)
                .into_bytes(),
            true,
            "mail_configuration_invalid\n",
        ),
    ] {
        let (refused, _) = configure(
            &admin, &current, &settings, "new", &candidate, &payload, approve,
        );
        assert_eq!(refused.stderr, error.as_bytes());
        assert!(!settings.path().exists());
    }
    let (configured, hash) = configure(&admin, &current, &settings, "new", password, PAYLOAD, true);
    assert!(configured.status.success(), "{configured:?}");
    let original = fs::read(settings.path()).unwrap();
    assert_eq!(original.len(), 8288);
    assert_eq!(
        fs::metadata(settings.path()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!original.windows(19).any(|v| v == b"sender@example.test"));
    let (refused, _) = configure(
        &admin,
        &current,
        &settings,
        &"0".repeat(64),
        password,
        PAYLOAD,
        true,
    );
    assert_eq!(refused.stderr, b"mail_configuration_hash_mismatch\n");
    assert_eq!(fs::read(settings.path()).unwrap(), original);
    let (updated, next) = configure(&admin, &current, &settings, &hash, password, PAYLOAD, true);
    assert!(updated.status.success(), "{updated:?}");
    assert_ne!(hash, next);
    assert_eq!(fs::read_dir(&settings.0).unwrap().count(), 3);
}
