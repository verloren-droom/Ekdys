//! Real human terminal -> actual CLI -> actual mTLS server -> original directory.
use super::*;

fn send_private(channel: &mut UnixStream, value: &serde_json::Value) {
    let bytes = Zeroizing::new(serde_json::to_vec(value).unwrap());
    channel
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .unwrap();
    channel.write_all(&bytes).unwrap();
}
fn read_private(channel: &mut UnixStream) -> io::Result<serde_json::Value> {
    let mut length = [0; 4];
    channel.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    assert!((1..=131072).contains(&length));
    let mut bytes = Zeroizing::new(vec![0; length]);
    channel.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

#[test]
#[ignore = "requires same-source EKDYS_TEST_CLI and Unix controlling PTY; explicit account terminal chain"]
fn actual_private_terminal_accounts_reject_revoke_rotate_and_recover() {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    assert!(cli.is_absolute() && cli.is_file());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pki = pki::Pki::new();
    let scenarios = [
        ("login-password", "login", true),
        ("login-password", "password", false),
        ("login-password", "cancel", false),
        ("login-password", "configuration", false),
        ("register-device", "cancel-signature", false),
        ("register-device", "reject", false),
        ("register-device", "directory", false),
        ("register-device", "register", true),
        ("login-device", "login", true),
        ("revoke-device", "revoke", true),
        ("register-device", "register", true),
        ("login-device", "login", true),
        ("rotate-password", "reject", false),
        ("rotate-password", "expired", false),
        ("rotate-password", "rotate", true),
        ("login-password", "login", true),
        ("rotate-password", "saved-failure", false),
        ("login-password", "login", true),
    ];
    // Independent rejection groups use independent accounts. The revoke ->
    // reenroll and rotate -> new-login journeys retain their durable ledger.
    for range in [0..4, 4..9, 9..12, 12..15, 15..18] {
        let directory = Directory::new();
        let mut current = fixture(&directory);
        let config_dir = directory.0.join("client");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&config_dir)
            .unwrap();
        let config = config_dir.join("servers.enc");
        let mut hash = change(&cli, &config, None, None);
        let mut generation = String::from("1");
        if range.start == 9 {
            enroll(&directory, &mut current);
        }
        for (offset, (operation, scenario, success)) in
            scenarios[range.clone()].iter().copied().enumerate()
        {
            let index = range.start + offset;

            eprintln!("account terminal scenario {index}: {operation} {scenario}");
            let original = fs::read(directory.path()).unwrap();
            let mode = match operation {
                "login-device" => "--serve-device",
                "login-password" => "--serve-user",
                "rotate-password" => "--serve-user-password",
                _ => "--serve-user-devices",
            };
            current["deviceGeneration"] = generation.clone().into();
            let (server, mut supervisor, ready) = server_for(&directory, &current, &pki, mode);
            hash = management::configure(&cli, &config, &hash, &pki, &ready, index == range.start);
            let original_config = fs::read(&config).unwrap();
            let (mut channel, input) = crate::supervision::private_channel();
            channel
                .set_read_timeout(Some(Duration::from_secs(22)))
                .unwrap();
            channel
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut command = terminal_driver("tests.integration.account.account_terminal");
            command.arg(&cli).stdin(Stdio::from(OwnedFd::from(input)));
            let driver =
                ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
            send_private(
                &mut channel,
                &serde_json::json!({
                    "scenario":scenario,"operation":operation,"success":success,
                    "record":config,"profile":hex(&PROFILE),"hash":hash,"root":hex(&[9;32]),
                    "package":root.join("tests/fixtures/plugins/peer-ts"),"authority":ready["instance"],
                    "deployment":"a".repeat(64),"user":current["id"],"generation":generation,"public":public_key(),
                    "password":if scenario=="password"{"0".repeat(64)}else{current["password"].as_str().unwrap().to_owned()},
                    "chain":std::str::from_utf8(pki.chain(0)).unwrap(),"key":std::str::from_utf8(&pki.key(0)).unwrap(),
                }),
            );
            let mut candidate = None;
            let completed = loop {
                let event = match read_private(&mut channel) {
                    Ok(event) => event,
                    Err(error) => {
                        let output = end(driver, false);
                        panic!(
                            "private terminal driver {error}: {}",
                            String::from_utf8_lossy(&output.stderr)
                        );
                    }
                };
                match event["event"].as_str().unwrap() {
                    "signature" => {
                        let message = decode_hex(event["message"].as_str().unwrap());
                        let domain: &[u8] = if operation == "login-device" {
                            b"Ekdys remote account device\0\x01"
                        } else {
                            b"Ekdys remote device enrollment\0\x01"
                        };
                        assert!(message.starts_with(domain));
                        let selected = ekdys_peer::account::DeviceSelection::parse(
                            &message[domain.len()..domain.len() + 120],
                        )
                        .unwrap();
                        assert_eq!(hex(&selected.instance), ready["instance"].as_str().unwrap());
                        assert_eq!(hex(&selected.deployment), "a".repeat(64));
                        assert_eq!(
                            format!("user:{}", hex(&selected.user)),
                            current["id"].as_str().unwrap()
                        );
                        assert_eq!(hex(&selected.key), public_key());
                        send_private(
                            &mut channel,
                            &serde_json::json!({"answer":if scenario=="cancel-signature" {"\u{3}".into()} else {hex(signer().sign(&message).as_ref())}}),
                        );
                    }
                    "command" => {
                        if scenario == "configuration" {
                            fs::write(&config, vec![0; original_config.len()]).unwrap();
                        }
                        send_private(
                            &mut channel,
                            &serde_json::json!({"answer":if scenario=="cancel" {"\u{3}"}else{"whoami"}}),
                        );
                    }
                    "candidate" => {
                        let value = event["candidate"].clone();
                        let observed = line(&mut supervisor);
                        for field in ["state", "recordHash", "revision"] {
                            assert_eq!(value[field], observed[field]);
                        }
                        if scenario == "directory" {
                            fs::write(directory.path(), vec![0; original.len()]).unwrap();
                        }
                        send_private(
                            &mut channel,
                            &serde_json::json!({"answer":if scenario=="reject" {"0".repeat(64)}else{value["recordHash"].as_str().unwrap().to_owned()}}),
                        );
                        candidate = Some(value);
                    }
                    "finished" => break event,
                    _ => panic!("unexpected private driver event"),
                }
            };
            end(driver, true);
            let changed = matches!(scenario, "register" | "revoke" | "rotate" | "saved-failure");
            end(server, success || scenario == "saved-failure");
            fs::write(&config, &original_config).unwrap();
            if !changed {
                if scenario == "directory" {
                    fs::write(directory.path(), &original).unwrap();
                }
                assert_eq!(fs::read(directory.path()).unwrap(), original);
                if scenario == "expired" {
                    assert!(completed["error"].as_str().unwrap().contains("deadline"));
                }
                continue;
            }
            let candidate = candidate.unwrap();
            let observed = line(&mut supervisor);
            assert_eq!(observed["state"], "committed");
            assert_eq!(observed["recordHash"], candidate["recordHash"]);
            current["recordHash"] = candidate["recordHash"].clone();
            let stopped = AtomicBool::new(false);
            let control = MailControl::new(Instant::now() + Duration::from_secs(15), &stopped);
            let mut owner = UserDirectory::open(
                &directory.path(),
                &"a".repeat(64),
                current["recordHash"].as_str().unwrap(),
                UserDirectoryKey::new(Zeroizing::new([7; 32])).unwrap(),
                &control,
            )
            .unwrap();
            if operation == "rotate-password" {
                assert!(
                    owner
                        .login(
                            current["id"].as_str().unwrap(),
                            current["password"].as_str().unwrap(),
                            Instant::now(),
                            &control
                        )
                        .is_err()
                );
                let receipt = completed["values"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|v| v.get("password").is_some())
                    .expect("one-time private delivery");
                let session = owner
                    .login(
                        current["id"].as_str().unwrap(),
                        receipt["password"].as_str().unwrap(),
                        Instant::now(),
                        &control,
                    )
                    .unwrap();
                session.logout();
                current["password"] = receipt["password"].clone();
                assert!(
                    owner
                        .select_device(
                            current["id"].as_str().unwrap(),
                            generation.parse().unwrap(),
                            &public_key(),
                            &control
                        )
                        .is_err()
                );
                if scenario == "saved-failure" {
                    assert_eq!(
                        completed["error"],
                        "peer_account_password_rotation_unknown\n"
                    );
                }
            } else {
                generation = candidate["deviceGeneration"].as_str().unwrap().to_owned();
                let selected = owner.select_device(
                    current["id"].as_str().unwrap(),
                    generation.parse().unwrap(),
                    &public_key(),
                    &control,
                );
                assert_eq!(selected.is_ok(), operation == "register-device");
            }
            owner.close().unwrap();
            assert_ne!(fs::read(directory.path()).unwrap(), original);
        }
        if range.start == 9 {
            assert_eq!(generation, "2");
        }
    }
}
