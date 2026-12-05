//! Actual secret-channel CLI rejection, commit, lost output and recovery.
use super::devices::{finish, fixture, line, start};
use super::*;

fn rotate(
    current: &serde_json::Value,
    reader: &mut std::io::BufReader<UnixStream>,
) -> serde_json::Value {
    assert_eq!(line(reader)["role"], "user");
    reader.get_mut().write_all(&[6]).unwrap();
    reader
        .get_mut()
        .write_all(current["password"].as_str().unwrap().as_bytes())
        .unwrap();
    let candidate = line(reader);
    assert_eq!(candidate["revokesAllDevices"], true);
    assert!(candidate.get("password").is_none());
    assert!(candidate["revision"].as_u64().unwrap() > current["revision"].as_u64().unwrap());
    candidate
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn ordinary_password_cli_rejects_wrong_proof_confirmation_and_extra_input() {
    let directory = Directory::new();
    let current = fixture(&directory);
    let original = fs::read(directory.path()).unwrap();
    for failure in ["password", "confirmation", "extra"] {
        let (child, mut reader) = start(&directory, &current, None);
        if failure == "password" {
            assert_eq!(line(&mut reader)["role"], "user");
            reader.get_mut().write_all(&[6]).unwrap();
            reader.get_mut().write_all(&[b'0'; 64]).unwrap();
        } else {
            let candidate = rotate(&current, &mut reader);
            let mut confirmation = decode_hex(candidate["recordHash"].as_str().unwrap());
            if failure == "confirmation" {
                confirmation[0] ^= 1;
            }
            if failure == "extra" {
                confirmation.push(1);
            }
            reader.get_mut().write_all(&confirmation).unwrap();
        }
        reader.get_mut().shutdown(Shutdown::Write).unwrap();
        let output = finish(child, reader, current["password"].as_str().unwrap());
        assert!(!output.status.success());
        let expected = match failure {
            "password" => b"account_unauthorized\n".as_slice(),
            "confirmation" => b"user_directory_confirmation\n".as_slice(),
            _ => b"account_input_invalid\n".as_slice(),
        };
        assert_eq!(output.stderr, expected);
        assert_eq!(fs::read(directory.path()).unwrap(), original);
    }
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn ordinary_password_cli_rotates_rejects_old_password_and_reopens_new_selection() {
    let directory = Directory::new();
    let mut current = fixture(&directory);
    let old = current.clone();
    let (child, mut reader) = start(&directory, &current, None);
    let candidate = rotate(&current, &mut reader);
    reader
        .get_mut()
        .write_all(&decode_hex(candidate["recordHash"].as_str().unwrap()))
        .unwrap();
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    let receipt = line(&mut reader);
    assert_eq!(receipt["recordHash"], candidate["recordHash"]);
    assert_eq!(receipt["revision"], candidate["revision"]);
    assert_eq!(receipt["id"], current["id"]);
    assert_eq!(receipt["role"], "user");
    assert_ne!(receipt["password"], current["password"]);
    let output = finish(child, reader, current["password"].as_str().unwrap());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        output.stdout,
        format!(
            "user_logged_in\nuser_password_changed {}\n",
            candidate["recordHash"].as_str().unwrap()
        )
        .as_bytes()
    );
    for bytes in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains(receipt["password"].as_str().unwrap()));
    }
    current = receipt;
    // The exact new selection rejects the old password; it never chooses a root.
    let mut wrong = current.clone();
    wrong["password"] = old["password"].clone();
    let (child, mut reader) = start(&directory, &wrong, None);
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    let output = finish(child, reader, wrong["password"].as_str().unwrap());
    assert_eq!(output.stderr, b"account_unauthorized\n");
    assert!(!output.status.success());
    let (child, mut reader) = start(&directory, &current, None);
    assert_eq!(line(&mut reader)["id"], current["id"]);
    reader.get_mut().write_all(&[1, 2]).unwrap();
    assert_eq!(line(&mut reader)["id"], current["id"]);
    // Logout ends the child session; finish observes EOF and its exit status.
    let output = finish(child, reader, current["password"].as_str().unwrap());
    assert!(output.status.success());
    assert_eq!(output.stdout, b"user_logged_in\nuser_logged_out\n");
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn ordinary_password_cli_lost_delivery_is_unknown_and_does_not_replay_or_roll_back() {
    use ekdys_server::accounts::{
        mail::MailControl,
        users::{UserDirectory, UserDirectoryKey},
    };
    use std::sync::atomic::AtomicBool;
    use zeroize::Zeroizing;
    let directory = Directory::new();
    let current = fixture(&directory);
    let original = fs::read(directory.path()).unwrap();
    let (child, mut reader) = start(&directory, &current, None);
    let candidate = rotate(&current, &mut reader);
    // Explicitly lose only the output half after saving the public candidate.
    reader.get_mut().shutdown(Shutdown::Read).unwrap();
    reader
        .get_mut()
        .write_all(&decode_hex(candidate["recordHash"].as_str().unwrap()))
        .unwrap();
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    let (output, timed_out) = child.finish(Duration::from_secs(17)).unwrap();
    assert!(!timed_out && !output.status.success());
    assert_eq!(output.stderr, b"user_password_rotation_unknown\n");
    assert_eq!(output.stdout, b"user_logged_in\n");
    assert_ne!(fs::read(directory.path()).unwrap(), original);
    for bytes in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains(current["password"].as_str().unwrap()));
    }
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(5), &cancelled);
    let mut owner = UserDirectory::open(
        &directory.path(),
        &"a".repeat(64),
        candidate["recordHash"].as_str().unwrap(),
        UserDirectoryKey::new(Zeroizing::new([7; 32])).unwrap(),
        &control,
    )
    .unwrap();
    assert_eq!(
        owner.selection().unwrap().revision(),
        candidate["revision"].as_u64().unwrap()
    );
    assert_eq!(
        owner
            .login(
                current["id"].as_str().unwrap(),
                current["password"].as_str().unwrap(),
                Instant::now(),
                &control
            )
            .err(),
        Some("account_unauthorized")
    );
    owner.close().unwrap();
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
    // Single-use delivery deliberately has no password getter or automatic retry.
}
