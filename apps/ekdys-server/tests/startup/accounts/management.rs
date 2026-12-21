//! Real administrator CLI mutations, without a public or synthetic-mail bypass.
use super::*;
use devices::{finish, line};
use std::{io::BufReader, os::unix::fs::MetadataExt};
#[path = "management/inspection.rs"]
mod inspection;
#[cfg(feature = "media")]
#[path = "management/media.rs"]
mod media;

pub(super) fn administrator(directory: &Directory) -> serde_json::Value {
    let (out, bytes) = invoke(directory, &"a".repeat(64), None, &[13; 32], false);
    assert!(out.status.success());
    serde_json::from_slice(&bytes).unwrap()
}
pub(super) fn start(
    admin: &Directory,
    credentials: &serde_json::Value,
    users: &Directory,
    mode: &str,
    extra: &[&str],
) -> (ChildOwner, BufReader<UnixStream>) {
    let (mut receiver, input) = crate::supervision::private_channel();
    receiver
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg(mode)
        .arg(admin.path())
        .arg("a".repeat(64))
        .arg(credentials["recordHash"].as_str().unwrap())
        .arg(users.path())
        .args(extra)
        .stdin(Stdio::from(OwnedFd::from(input)));
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    receiver.write_all(&[13; 32]).unwrap();
    receiver
        .write_all(credentials["password"].as_str().unwrap().as_bytes())
        .unwrap();
    receiver.write_all(&[7; 32]).unwrap();
    (child, BufReader::new(receiver))
}
pub(super) fn confirm(reader: &mut BufReader<UnixStream>, hash: &str) {
    reader.get_mut().write_all(&decode_hex(hash)).unwrap();
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn administrator_cli_finishes_only_selected_empty_initialization_without_resetting_budget() {
    let admin = Directory::new();
    let credentials = administrator(&admin);
    let password = credentials["password"].as_str().unwrap();
    let users = Directory::new();
    let (child, mut reader) = start(&admin, &credentials, &users, "--initialize-users", &[]);
    let selected = line(&mut reader);
    let hash = selected["recordHash"].as_str().unwrap();
    // Force only the second create-only publication to fail, after exact
    // confirmation. The first encrypted record must remain recoverable.
    let budget = users.path().with_file_name("accounts.enc.attempts.enc");
    fs::DirBuilder::new().mode(0o700).create(&budget).unwrap();
    confirm(&mut reader, hash);
    let out = finish(child, reader, password);
    assert_eq!(out.stderr, b"user_directory_initialization_unknown\n");
    let original = fs::read(users.path()).unwrap();
    fs::remove_dir(&budget).unwrap();
    let (child, mut reader) = start(
        &admin,
        &credentials,
        &users,
        "--finish-users-initialization",
        &[hash],
    );
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    assert_eq!(line(&mut reader), selected);
    let out = finish(child, reader, password);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"users_initialization_finished\n");
    let initial = fs::read(&budget).unwrap();
    let (child, mut reader) = start(
        &admin,
        &credentials,
        &users,
        "--finish-users-initialization",
        &[hash],
    );
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    assert_eq!(line(&mut reader), selected);
    assert!(finish(child, reader, password).status.success());
    assert_eq!(fs::read(budget).unwrap(), initial);
    assert_eq!(fs::read(users.path()).unwrap(), original);
    let active = Directory::new();
    let current = devices::fixture(&active);
    let (child, mut reader) = start(
        &admin,
        &credentials,
        &active,
        "--finish-users-initialization",
        &[current["recordHash"].as_str().unwrap()],
    );
    reader.get_mut().shutdown(Shutdown::Write).unwrap();
    assert_eq!(
        finish(child, reader, password).stderr,
        b"user_directory_not_initial\n"
    );
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn administrator_cli_initializes_only_confirmed_directory_and_reconciles_unknown_delivery() {
    let admin = Directory::new();
    let credentials = administrator(&admin);
    let password = credentials["password"].as_str().unwrap();
    let users = Directory::new();
    let (child, mut reader) = start(&admin, &credentials, &users, "--initialize-users", &[]);
    let proposal = line(&mut reader);
    assert_eq!(proposal["revision"], 0);
    assert!(!users.path().exists());
    confirm(&mut reader, &"0".repeat(64));
    let out = finish(child, reader, password);
    assert_eq!(out.stderr, b"user_directory_confirmation\n");
    assert!(!out.status.success() && !users.path().exists());
    // Lose delivery only after retaining and confirming the exact proposal.
    let (child, mut reader) = start(&admin, &credentials, &users, "--initialize-users", &[]);
    let proposal = line(&mut reader);
    reader.get_mut().shutdown(Shutdown::Read).unwrap();
    confirm(&mut reader, proposal["recordHash"].as_str().unwrap());
    let (out, timed_out) = child.finish(Duration::from_secs(17)).unwrap();
    assert!(!timed_out && !out.status.success());
    assert_eq!(out.stderr, b"user_activation_unknown\n");
    assert_eq!(fs::metadata(users.path()).unwrap().mode() & 0o777, 0o600);
    use ekdys_server::accounts::{
        mail::MailControl,
        users::{UserDirectory, UserDirectoryKey},
    };
    use std::sync::atomic::AtomicBool;
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(5), &cancelled);
    let owner = UserDirectory::open(
        &users.path(),
        &"a".repeat(64),
        proposal["recordHash"].as_str().unwrap(),
        UserDirectoryKey::new(zeroize::Zeroizing::new([7; 32])).unwrap(),
        &control,
    )
    .unwrap();
    owner.close().unwrap();
    let original = fs::read(users.path()).unwrap();
    let (child, reader) = start(&admin, &credentials, &users, "--initialize-users", &[]);
    assert_eq!(finish(child, reader, password).stderr, b"account_exists\n");
    assert_eq!(fs::read(users.path()).unwrap(), original);
    // New explicit target can recover normally after rejected/unknown operations.
    let next = Directory::new();
    let (child, mut reader) = start(&admin, &credentials, &next, "--initialize-users", &[]);
    let proposal = line(&mut reader);
    confirm(&mut reader, proposal["recordHash"].as_str().unwrap());
    assert_eq!(line(&mut reader), proposal);
    let out = finish(child, reader, password);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"users_initialized\n");
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn administrator_cli_disablement_rechecks_authority_and_prevents_old_password_login() {
    let admin = Directory::new();
    let credentials = administrator(&admin);
    let users = Directory::new();
    let mut user = devices::fixture(&users);
    let password = credentials["password"].as_str().unwrap();
    let extra = [
        user["recordHash"].as_str().unwrap(),
        user["id"].as_str().unwrap(),
    ];
    let original = fs::read(users.path()).unwrap();
    let (child, mut reader) = start(&admin, &credentials, &users, "--disable-user", &extra);
    let proposal = line(&mut reader);
    fs::set_permissions(admin.path(), fs::Permissions::from_mode(0o644)).unwrap();
    confirm(&mut reader, proposal["recordHash"].as_str().unwrap());
    assert_eq!(
        finish(child, reader, password).stderr,
        b"account_permissions\n"
    );
    assert_eq!(fs::read(users.path()).unwrap(), original);
    fs::set_permissions(admin.path(), fs::Permissions::from_mode(0o600)).unwrap();
    let (child, mut reader) = start(&admin, &credentials, &users, "--disable-user", &extra);
    let proposal = line(&mut reader);
    confirm(&mut reader, proposal["recordHash"].as_str().unwrap());
    assert_eq!(line(&mut reader), proposal);
    let out = finish(child, reader, password);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"user_disabled\n");
    user["recordHash"] = proposal["recordHash"].clone();
    let (child, reader) = devices::start(&users, &user, None);
    let out = finish(child, reader, user["password"].as_str().unwrap());
    assert_eq!(out.stderr, b"account_unauthorized\n");
    assert!(out.stdout.is_empty());
    for secret in [
        password,
        user["password"].as_str().unwrap(),
        "cli-device@example.test",
    ] {
        assert!(!fs::read_to_string(users.path()).unwrap().contains(secret));
    }
}

#[test]
#[cfg_attr(
    feature = "sqlcipher",
    ignore = "additional account journey; run accounts:: --ignored after the original native storage plan"
)]
fn administrator_cli_revokes_exact_and_all_devices_then_password_can_reenroll() {
    let admin = Directory::new();
    let credentials = administrator(&admin);
    let users = Directory::new();
    let mut current = devices::fixture(&users);
    devices::enroll_cli(&users, &mut current, 1);
    for (selection, generation) in [("1", 2_u64), ("ALL", 3)] {
        let hash = current["recordHash"].as_str().unwrap().to_owned();
        let id = current["id"].as_str().unwrap().to_owned();
        let original = fs::read(users.path()).unwrap();
        let (child, mut reader) = start(
            &admin,
            &credentials,
            &users,
            "--revoke-user-devices",
            &[&hash, &id, selection],
        );
        let _candidate = line(&mut reader);
        confirm(&mut reader, &"0".repeat(64));
        let out = finish(child, reader, credentials["password"].as_str().unwrap());
        assert!(!out.status.success());
        assert_eq!(out.stderr, b"user_directory_confirmation\n");
        assert_eq!(fs::read(users.path()).unwrap(), original);
        let (child, mut reader) = start(
            &admin,
            &credentials,
            &users,
            "--revoke-user-devices",
            &[&hash, &id, selection],
        );
        let candidate = line(&mut reader);
        confirm(&mut reader, candidate["recordHash"].as_str().unwrap());
        assert_eq!(line(&mut reader), candidate);
        let out = finish(child, reader, credentials["password"].as_str().unwrap());
        assert!(out.status.success());
        assert_eq!(out.stdout, b"user_devices_revoked\n");
        current["recordHash"] = candidate["recordHash"].clone();
        let (child, reader) = devices::start(&users, &current, Some(generation - 1));
        assert!(
            finish(child, reader, current["password"].as_str().unwrap())
                .stderr
                .ends_with(b"account_unauthorized\n")
        );
        devices::enroll_cli(&users, &mut current, generation);
    }
}
