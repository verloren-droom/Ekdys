//! Private inspection through the real administrator and directory lifecycle.
use super::*;

#[test]
fn inspection_encoding_bounds_all_rows_and_escapes_text_without_exposing_verifiers() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    // Codec upper-bound fixture only: do not publish this synthetic state or
    // bypass normal activation in any lifecycle/integration journey.
    owner.0.as_mut().unwrap().users = (0..CAPACITY)
        .map(|index| User {
            id: [index as u8 + 1; 16],
            email: secret(&"\"".repeat(254)),
            enabled: index % 2 == 0,
            material: Zeroizing::new([251; 64]),
            device_generation: u64::MAX,
            devices: (0..DEVICES)
                .map(|index| Device::signing_key(u64::MAX - index as u64, [index as u8 + 1; 32]))
                .collect(),
        })
        .collect();
    owner.0.as_mut().unwrap().permissions = (1..=permissions::CAPACITY)
        .map(|index| permissions::Entry {
            revision: index as u64,
            user: [1; 16],
            credential: Zeroizing::new([251; 32]),
            issuer: [2; 16],
            issuer_hash: [3; 32],
            object: [4; 32],
            issued: u64::MAX - 900_000,
            expires: u64::MAX,
            granted: true,
        })
        .collect();
    let mut bytes = Zeroizing::new(Vec::new());
    let mut administrator = admin.login();
    administrator
        .inspect_users(&mut owner, &mut *bytes, &control)
        .unwrap();
    assert!(bytes.len() <= 131_072);
    assert_eq!(bytes.iter().filter(|b| **b == b'\n').count(), 1);
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let users = value["users"].as_array().unwrap();
    assert_eq!(users.len(), CAPACITY);
    for user in users {
        assert_eq!(user.as_object().unwrap().len(), 4);
        assert_eq!(user["email"], "\"".repeat(254));
        let devices = user["devices"].as_array().unwrap();
        assert_eq!(devices.len(), DEVICES);
        assert_eq!(devices[0]["generation"], u64::MAX.to_string());
        assert_eq!(devices[0].as_object().unwrap().len(), 2);
    }
    assert!(!bytes.windows(64).any(|v| v == [251; 64]));
    owner.close().unwrap();
    administrator.logout();
}

#[test]
fn administrator_inspection_finds_devices_then_disablement_revokes_old_sessions() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut administrator = admin.login();
    let mut bytes = Zeroizing::new(Vec::new());
    administrator
        .inspect_users(&mut owner, &mut *bytes, &control)
        .unwrap();
    let empty: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(empty["users"], serde_json::json!([]));
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "inspect@example.test",
        &control,
    );
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let pair = devices::signer(51);
    assert_eq!(
        devices::enroll(&mut owner, &mut session, &pair, &control),
        1
    );
    let hash = owner.selection().unwrap().record_hash().to_owned();
    let original = fs::read(directory.path()).unwrap();
    let attempts = fs::read(directory.path().with_file_name("users.enc.attempts.enc")).unwrap();
    bytes.clear();
    administrator
        .inspect_users(&mut owner, &mut *bytes, &control)
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report.as_object().unwrap().len(), 7);
    assert_eq!(report["mediaPermissions"], serde_json::json!([]));
    assert_eq!(report["mediaArchiveHash"], serde_json::Value::Null);
    assert_eq!(report["mediaArchivedMillis"], "0");
    assert_eq!(report["version"], 1);
    assert_eq!(report["recordHash"], hash);
    assert_eq!(report["revision"], 2);
    assert_eq!(
        report["users"],
        serde_json::json!([{
            "id": id, "email":"inspect@example.test", "enabled":true,
            "devices":[{"generation":"1","publicKey":devices::public(&pair)}],
        }])
    );
    assert!(
        !bytes
            .windows(password.len())
            .any(|v| v == password.as_bytes())
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    assert_eq!(
        fs::read(directory.path().with_file_name("users.enc.attempts.enc")).unwrap(),
        attempts
    );
    assert_eq!(whoami(&mut owner, &mut session, &control).unwrap(), id);
    let change = administrator
        .prepare_user_disablement(
            &mut owner,
            report["users"][0]["id"].as_str().unwrap(),
            &control,
        )
        .unwrap();
    let hash = change.candidate().record_hash().to_owned();
    change.commit(&hash).unwrap();
    assert_eq!(
        whoami(&mut owner, &mut session, &control).err(),
        Some("account_session_revoked")
    );
    bytes.clear();
    administrator
        .inspect_users(&mut owner, &mut *bytes, &control)
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report["users"][0]["enabled"], false);
    assert_eq!(report["users"][0]["devices"].as_array().unwrap().len(), 1);
    owner.close().unwrap();
    administrator.logout();
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("account_unauthorized")
    );
    let mut administrator = admin.login();
    administrator
        .inspect_users(&mut owner, std::io::sink(), &control)
        .unwrap();
    owner.close().unwrap();
    administrator.logout();
}

#[test]
fn inspection_wrong_deployment_revoked_source_and_cancel_never_release_a_report() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let other = Admin::new(OTHER);
    let cancel = AtomicBool::new(false);
    let initial = control(&cancel);
    let owner = directory.init(&initial);
    let hash = owner.selection().unwrap().record_hash().to_owned();
    owner.close().unwrap();
    for scenario in [
        "deployment",
        "admin",
        "users",
        "budget",
        "cancel",
        "expired",
    ] {
        let mut owner = directory.open(&hash, &initial);
        let mut administrator = if scenario == "deployment" {
            other.login()
        } else {
            admin.login()
        };
        let source = if scenario == "admin" {
            admin.directory.path()
        } else if scenario == "budget" {
            directory.path().with_file_name("users.enc.attempts.enc")
        } else {
            directory.path()
        };
        if matches!(scenario, "admin" | "users" | "budget") {
            fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let stopped = AtomicBool::new(scenario == "cancel");
        let deadline = if scenario == "expired" {
            Instant::now()
        } else {
            initial.deadline()
        };
        let control = MailControl::new(deadline, &stopped);
        let mut output = Vec::new();
        assert!(
            administrator
                .inspect_users(&mut owner, &mut output, &control)
                .is_err(),
            "{scenario}"
        );
        assert!(output.is_empty(), "{scenario}");
        if matches!(scenario, "admin" | "users" | "budget") {
            fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(owner.selection().err(), Some("user_directory_retired"));
        assert_eq!(
            administrator.inspect_users(&mut owner, std::io::sink(), &initial),
            Err("account_session_closed")
        );
        owner.close().unwrap();
        administrator.logout();
    }
    directory.open(&hash, &initial).close().unwrap();
}

#[test]
fn inspection_partial_output_and_mid_delivery_revocation_retire_both_owners() {
    struct Output<'a> {
        revoke: &'a Path,
        fail: bool,
        bytes: Vec<u8>,
    }
    impl Write for Output<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.fail {
                if !self.bytes.is_empty() {
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                self.bytes.push(bytes[0]);
                return Ok(1);
            }
            self.bytes.extend_from_slice(bytes);
            fs::set_permissions(self.revoke, fs::Permissions::from_mode(0o644))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let owner = directory.init(&control);
    let hash = owner.selection().unwrap().record_hash().to_owned();
    owner.close().unwrap();
    for fail in [true, false] {
        let mut owner = directory.open(&hash, &control);
        let mut administrator = admin.login();
        let mut output = Output {
            revoke: &admin.directory.path(),
            fail,
            bytes: Vec::new(),
        };
        assert!(
            administrator
                .inspect_users(&mut owner, &mut output, &control)
                .is_err()
        );
        assert!(!output.bytes.is_empty());
        fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(owner.selection().err(), Some("user_directory_retired"));
        assert_eq!(
            administrator.inspect_users(&mut owner, std::io::sink(), &control),
            Err("account_session_closed")
        );
        owner.close().unwrap();
        administrator.logout();
    }
    let mut owner = directory.open(&hash, &control);
    admin
        .login()
        .inspect_users(&mut owner, std::io::sink(), &control)
        .unwrap();
    owner.close().unwrap();
}

#[test]
fn oversized_private_inspection_rejects_before_any_delivery() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    // Exercise the output bound even if a future internal producer violates the
    // normal email limit. The private sink must see no partial account report.
    owner.0.as_mut().unwrap().users.push(User {
        id: [1; 16],
        email: secret(&"\"".repeat(131_072)),
        enabled: true,
        material: Zeroizing::new([251; 64]),
        device_generation: 0,
        devices: Vec::new(),
    });
    let mut output = Vec::new();
    let mut administrator = admin.login();
    assert_eq!(
        administrator.inspect_users(&mut owner, &mut output, &control),
        Err("user_directory_inspection_limit")
    );
    assert!(output.is_empty());
    assert_eq!(owner.selection().err(), Some("user_directory_retired"));
    administrator.logout();
    owner.close().unwrap();
}
