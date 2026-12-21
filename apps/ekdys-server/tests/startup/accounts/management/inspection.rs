//! Actual administrator query, explicit disablement and normal owner recovery.
use super::*;

#[test]
#[cfg(not(feature = "media"))]
fn media_policy_without_component_rejects_before_any_private_terminal_or_file_access() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .args([
            "setup",
            "users",
            "media-permission",
            "unopened-admin",
            &"a".repeat(64),
            &"b".repeat(64),
            "unopened-users",
            &"c".repeat(64),
        ])
        .stdin(Stdio::null());
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let (out, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
    assert!(!timed_out && !out.status.success());
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"media_component_unavailable\n");
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn private_self_mailbox_change_authenticates_confirms_target_and_refuses_without_sending() {
    let admin = Directory::new();
    let credentials = administrator(&admin);
    let users = Directory::new();
    let current = devices::fixture(&users);
    let mail = Directory::new();
    let material = synthetic_tls(&mail.0);
    let start = material
        .windows(27)
        .position(|v| v == b"-----BEGIN CERTIFICATE-----")
        .unwrap();
    let roots = mail.0.join("roots.pem");
    fs::write(&roots, &material[start..]).unwrap();
    let (out, mail_hash) = super::super::mail_configuration::configure(
        &admin,
        &credentials,
        &mail,
        "new",
        credentials["password"].as_str().unwrap(),
        super::super::mail_configuration::PAYLOAD,
        true,
    );
    assert!(out.status.success());
    let input = zeroize::Zeroizing::new(serde_json::to_vec(&serde_json::json!({
        "userRoot":hex(&[7;32]),"mailRoot":hex(&[21;32]),"deployment":"a".repeat(64),
        "mailHash":mail_hash,"userHash":current["recordHash"],"userId":current["id"],"userPassword":current["password"],
    })).unwrap());
    let mut command = terminal_driver("tests.integration.account.email_change");
    command
        .arg(env!("CARGO_BIN_EXE_ekdys-server"))
        .arg(users.path())
        .arg(mail.path())
        .arg(roots)
        .stdin(Stdio::piped());
    let mut child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    child.take_stdin().unwrap().write_all(&input).unwrap();
    let (out, timed_out) = child.finish(Duration::from_secs(30)).unwrap();
    assert!(
        !timed_out && out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"private self mailbox change: 5 authentication/selection/refusal scenarios passed; no mail submitted\n");
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn administrator_private_recovery_confirms_original_target_and_declines_without_sending() {
    let admin = Directory::new();
    let credentials = administrator(&admin);
    let users = Directory::new();
    let current = devices::fixture(&users);
    let mail = Directory::new();
    let material = synthetic_tls(&mail.0);
    let start = material
        .windows(27)
        .position(|v| v == b"-----BEGIN CERTIFICATE-----")
        .unwrap();
    let roots = mail.0.join("roots.pem");
    fs::write(&roots, &material[start..]).unwrap();
    let (out, mail_hash) = super::super::mail_configuration::configure(
        &admin,
        &credentials,
        &mail,
        "new",
        credentials["password"].as_str().unwrap(),
        super::super::mail_configuration::PAYLOAD,
        true,
    );
    assert!(out.status.success());
    let input = zeroize::Zeroizing::new(serde_json::to_vec(&serde_json::json!({
        "adminRoot":hex(&[13;32]),"userRoot":hex(&[7;32]),"mailRoot":hex(&[21;32]),"deployment":"a".repeat(64),
        "adminHash":credentials["recordHash"],"adminPassword":credentials["password"],"mailHash":mail_hash,
        "userHash":current["recordHash"],"userId":current["id"],"userPassword":current["password"],
    })).unwrap());
    let mut command = terminal_driver("tests.integration.account.user_recovery");
    command
        .arg(env!("CARGO_BIN_EXE_ekdys-server"))
        .arg(admin.path())
        .arg(users.path())
        .arg(mail.path())
        .arg(roots)
        .stdin(Stdio::piped());
    let mut child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    child.take_stdin().unwrap().write_all(&input).unwrap();
    let (out, timed_out) = child.finish(Duration::from_secs(30)).unwrap();
    assert!(
        !timed_out && out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"administrator private recovery: 5 selection/refusal scenarios passed; no mail submitted\n");
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn administrator_cli_inspects_selected_users_disables_target_and_reopens_without_secret_output() {
    let admin = Directory::new();
    let credentials = administrator(&admin);
    let users = Directory::new();
    let mut current = devices::fixture(&users);
    let admin_password = credentials["password"].as_str().unwrap();
    let password = current["password"].as_str().unwrap().to_owned();
    let hash = current["recordHash"].as_str().unwrap();
    let original = fs::read(users.path()).unwrap();
    let budget = users.path().with_file_name("accounts.enc.attempts.enc");
    let attempts = fs::read(&budget).unwrap();
    for scenario in ["extra", "legal", "disconnect", "recovery"] {
        let (child, mut reader) = start(&admin, &credentials, &users, "--inspect-users", &[hash]);
        if scenario == "extra" {
            reader.get_mut().write_all(&[1]).unwrap();
        }
        if scenario == "disconnect" {
            reader.get_mut().shutdown(Shutdown::Read).unwrap();
        }
        reader.get_mut().shutdown(Shutdown::Write).unwrap();
        if matches!(scenario, "legal" | "recovery") {
            let value = line(&mut reader);
            assert_eq!(value["recordHash"], hash);
            assert_eq!(value["revision"], 1);
            assert_eq!(
                value["users"],
                serde_json::json!([{
                    "id":current["id"],"email":"cli-device@example.test","enabled":true,"devices":[],
                }])
            );
            assert!(value.get("password").is_none());
        }
        let out = finish(child, reader, admin_password);
        assert_eq!(
            out.status.success(),
            matches!(scenario, "legal" | "recovery")
        );
        if scenario == "extra" {
            assert_eq!(out.stderr, b"account_input_invalid\n");
        }
        if scenario == "disconnect" {
            assert_eq!(out.stderr, b"user_directory_inspection_output_failed\n");
        }
        for bytes in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains(&password));
            assert!(!String::from_utf8_lossy(bytes).contains("cli-device@example.test"));
        }
        assert_eq!(fs::read(users.path()).unwrap(), original);
        assert_eq!(fs::read(&budget).unwrap(), attempts);
    }
    let (child, mut reader) = start(
        &admin,
        &credentials,
        &users,
        "--disable-user",
        &[hash, current["id"].as_str().unwrap()],
    );
    let selected = line(&mut reader);
    confirm(&mut reader, selected["recordHash"].as_str().unwrap());
    assert_eq!(line(&mut reader), selected);
    assert!(finish(child, reader, admin_password).status.success());
    current["recordHash"] = selected["recordHash"].clone();
    let (child, mut reader) = start(
        &admin,
        &credentials,
        &users,
        "--inspect-users",
        &[current["recordHash"].as_str().unwrap()],
    );
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    assert_eq!(line(&mut reader)["users"][0]["enabled"], false);
    assert!(finish(child, reader, admin_password).status.success());
    let (child, reader) = devices::start(&users, &current, None);
    assert_eq!(
        finish(child, reader, &password).stderr,
        b"account_unauthorized\n"
    );
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn administrator_private_terminal_inspection_confirms_target_rejects_cancel_and_recovers() {
    let admin = Directory::new();
    let credentials = administrator(&admin);
    let users = Directory::new();
    let current = devices::fixture(&users);
    let input = zeroize::Zeroizing::new(serde_json::to_vec(&serde_json::json!({
        "adminRoot":hex(&[13;32]),"userRoot":hex(&[7;32]),"deployment":"a".repeat(64),
        "adminHash":credentials["recordHash"],"adminPassword":credentials["password"],
        "userHash":current["recordHash"],"userId":current["id"],"userPassword":current["password"],
    })).unwrap());
    let mut command = terminal_driver("tests.integration.account.user_inspection");
    command
        .arg(env!("CARGO_BIN_EXE_ekdys-server"))
        .arg(admin.path())
        .arg(users.path())
        .stdin(Stdio::piped());
    let mut child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    child.take_stdin().unwrap().write_all(&input).unwrap();
    let (out, timed_out) = child.finish(Duration::from_secs(30)).unwrap();
    assert!(
        !timed_out && out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.stdout,
        b"administrator private inspection: 4 scenarios passed\n"
    );
    for value in [
        credentials["password"].as_str().unwrap(),
        current["password"].as_str().unwrap(),
        "cli-device@example.test",
    ] {
        for bytes in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains(value));
        }
    }
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn administrator_private_device_revocation_uses_sanitized_launcher_and_password_recovers() {
    let admin = Directory::new();
    let credentials = administrator(&admin);
    let users = Directory::new();
    let mut current = devices::fixture(&users);
    devices::enroll_cli(&users, &mut current, 1);
    let input = zeroize::Zeroizing::new(serde_json::to_vec(&serde_json::json!({
        "adminRoot":hex(&[13;32]),"userRoot":hex(&[7;32]),"deployment":"a".repeat(64),
        "adminHash":credentials["recordHash"],"adminPassword":credentials["password"],
        "userHash":current["recordHash"],"userId":current["id"],"userPassword":current["password"],
    })).unwrap());
    let mut command = terminal_driver("tests.integration.account.user_device_revocation");
    command
        .arg(env!("CARGO_BIN_EXE_ekdys-server"))
        .arg(admin.path())
        .arg(users.path())
        .stdin(Stdio::piped());
    let mut child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    child.take_stdin().unwrap().write_all(&input).unwrap();
    let (out, timed_out) = child.finish(Duration::from_secs(30)).unwrap();
    assert!(
        !timed_out && out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    current["recordHash"] = receipt["recordHash"].clone();
    let (child, reader) = devices::start(&users, &current, Some(1));
    assert_eq!(
        finish(child, reader, current["password"].as_str().unwrap()).stderr,
        b"account_unauthorized\n"
    );
    devices::enroll_cli(&users, &mut current, 2);
}
