//! Actual ekdys-server and encrypted ekdys-cli password authentication frontend.
use super::*;
use ekdys_peer::account::announcement::{Change, Style, Trigger};
use ekdys_server::accounts::announcements::Announcements;

fn announcement_store(directory: &Directory) -> (PathBuf, [u8; 32], Announcements) {
    let path = directory.path().with_file_name("announcement.enc");
    let key = [29; 32];
    Announcements::initialize(&path, &"a".repeat(64), Zeroizing::new(key)).unwrap();
    let publisher = Announcements::open(&path, &"a".repeat(64), Zeroizing::new(key)).unwrap();
    (path, key, publisher)
}

#[test]
#[ignore = "requires EKDYS_TEST_CLI built from the same sources"]
fn actual_live_account_override_verifies_target_then_survives_idle_on_one_connection() {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    let pki = pki::Pki::new();
    let directory = Directory::new();
    let current = fixture(&directory);
    let client = directory.0.join("client");
    fs::DirBuilder::new().mode(0o700).create(&client).unwrap();
    let config = client.join("servers.enc");
    let initial = change(&cli, &config, None, None);
    let announcement_dir = Directory::new();
    let (announcement, key, publisher) = announcement_store(&announcement_dir);
    let (server, _supervisor, ready) = server_with_features(
        &directory,
        &current,
        &pki,
        "--serve-user-session",
        false,
        None,
        Some((&announcement, &key)),
    );
    let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
    let origin = format!("https://peer.ekdys.test:{}", address.port());
    let mut add = serde_json::json!({
        "operation":"add", "id":"nas", "origin":origin,
        "address":"127.0.0.1", "certificate":pki.pin(1), "crl_sha256":pki::hash(&pki.crls),
        "roots":std::str::from_utf8(&pki.root).unwrap(), "crls":std::str::from_utf8(&pki.crls).unwrap(),
    });
    let hash = change(&cli, &config, Some(&initial), Some(add.clone()));
    add["id"] = "default-test".into();
    add["origin"] = "https://peer.ekdys.test:1".into();
    let hash = change(&cli, &config, Some(&hash), Some(add));
    let hash = change(
        &cli,
        &config,
        Some(&hash),
        Some(serde_json::json!({
            "operation":"default", "server":"default-test",
        })),
    );
    let package =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/peer-ts");
    let manifest = serde_json::from_slice::<serde_json::Value>(
        &fs::read(package.join("plugin.json")).unwrap(),
    )
    .unwrap();
    let hash = change(
        &cli,
        &config,
        Some(&hash),
        Some(serde_json::json!({
            "operation":"bind", "package":package, "instance":manifest["name"], "server":"nas",
        })),
    );
    let commitment = serde_json::json!({
        "origin":origin, "address":"127.0.0.1", "certificate":pki.pin(1),
        "crlSha256":pki::hash(&pki.crls), "rootsSha256":pki::hash(&pki.root),
    });
    let digest = pki::hash(commitment.to_string().as_bytes());
    let request = |digest: &str| {
        serde_json::json!({
            "operation":"password", "authority":ready["instance"], "deployment":"a".repeat(64),
            "user":current["id"], "password":current["password"],
            "chain":std::str::from_utf8(pki.chain(0)).unwrap(), "key":std::str::from_utf8(&pki.key(0)).unwrap(),
            "target":{"package":package, "connectionSha256":digest},
        })
    };
    let (rejected, mut channel) = cli_start(&cli, &config, "connect-account", Some(&hash));
    send(&mut channel, &request(&"f".repeat(64)));
    assert!(receive(&mut channel, 2).is_err());
    assert_eq!(end(rejected, false).stderr, b"server_origin_mismatch\n");
    let (child, mut channel) = cli_start(&cli, &config, "connect-account", Some(&hash));
    send(&mut channel, &request(&digest));
    let connected = receive(&mut channel, 2).unwrap();
    assert_eq!(connected["id"], current["id"]);
    assert_eq!(connected["state"], "logged-in");
    assert!(connected.get("token").is_none());
    let command =
        |operation, sequence| serde_json::json!({"operation":operation,"sequence":sequence});
    send(&mut channel, &command("profile", 1));
    let profile = receive(&mut channel, 2).unwrap();
    assert_eq!(profile["present"], false);
    assert_eq!(
        profile["nickname"],
        format!("User-{}", &current["id"].as_str().unwrap()[5..13])
    );
    let mut pixels = Zeroizing::new(vec![0xa5; ekdys_peer::account::avatar::MAX_BYTES]);
    for frame in pixels
        .as_chunks_mut::<{ ekdys_peer::account::avatar::FRAME_BYTES }>()
        .0
    {
        frame[..2].copy_from_slice(&100u16.to_be_bytes());
    }
    send(&mut channel, &command("setavatar", 2));
    send_bytes(&mut channel, pixels.clone());
    let submitted = receive(&mut channel, 2).unwrap();
    assert_eq!(submitted["state"], "avatar-submitted");
    assert_eq!(submitted["published"], true);
    send(&mut channel, &command("profile", 3));
    assert_eq!(receive(&mut channel, 2).unwrap()["present"], true);
    assert_eq!(*receive_bytes(&mut channel, 2).unwrap(), *pixels);
    let avatars = fs::read_dir(&directory.0)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("avatar-")
        })
        .collect::<Vec<_>>();
    assert_eq!(avatars.len(), 1);
    let record = fs::read(&avatars[0]).unwrap();
    assert_eq!(record.len(), (pixels.len() + 28 + 48) * 2);
    assert!(!record.windows(32).any(|window| window == &pixels[..32]));
    let idle = match std::env::var("EKDYS_TEST_ACCOUNT_IDLE_SECONDS") {
        Ok(value) => {
            let seconds = value.parse().expect("numeric idle sample duration");
            assert!((26..=90).contains(&seconds));
            Duration::from_secs(seconds)
        }
        Err(std::env::VarError::NotPresent) => {
            ekdys_peer::account::live::HEARTBEAT + Duration::from_secs(1)
        }
        Err(error) => panic!("invalid idle sample setting: {error}"),
    };
    let at = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
        + 15_000;
    let other = publisher
        .change(
            Change::Create {
                style: Style::Dialog,
                title: "Different recipient".into(),
                text: "Do not deliver outside the selection".into(),
                trigger: Trigger::Immediate,
                at: None,
                recipients: Some(vec![format!("user:{}", "f".repeat(32))]),
            },
            &|| Ok(()),
        )
        .unwrap();
    let rule = publisher
        .change(
            Change::Create {
                style: Style::Toast,
                text: "Fixture notice".into(),
                trigger: Trigger::Scheduled,
                at: Some(at),
                recipients: Some(vec![current["id"].as_str().unwrap().into()]),
                title: "Fixture notice".into(),
            },
            &|| Ok(()),
        )
        .unwrap();
    let poll = |sequence, ack: Option<&str>, showing: Option<&str>| serde_json::json!({"operation":"announcement","sequence":sequence,"poll":{"ack":ack,"showing":showing}});
    send(&mut channel, &poll(4, None, None));
    assert_eq!(
        receive(&mut channel, 2).unwrap()["announcement"],
        serde_json::json!({"active":false,"notice":null})
    );
    eprintln!("ekdys_account_idle_begins");
    std::thread::sleep(idle);
    eprintln!("ekdys_account_idle_ends");
    send(&mut channel, &poll(5, None, None));
    let notice = receive(&mut channel, 2).unwrap();
    assert_eq!(notice["state"], "announcement");
    let id = notice["announcement"]["notice"]["id"].as_str().unwrap();
    assert_eq!(
        notice["announcement"],
        serde_json::json!({"active":false,"notice":{"id":id,"style":"toast","text":"Fixture notice","title":"Fixture notice","publishedAt":at}})
    );
    send(&mut channel, &poll(6, Some(id), Some(id)));
    assert_eq!(
        receive(&mut channel, 2).unwrap()["announcement"],
        serde_json::json!({"active":true,"notice":null})
    );
    send(&mut channel, &poll(7, None, None));
    assert_eq!(
        receive(&mut channel, 2).unwrap()["announcement"],
        serde_json::json!({"active":false,"notice":null})
    );
    let history = |sequence, rule: Option<&str>| {
        serde_json::json!({
            "operation":"announcement", "sequence":sequence,
            "poll":{"history":{"rule":rule}}
        })
    };
    send(&mut channel, &history(8, None));
    assert_eq!(
        receive(&mut channel, 2).unwrap()["announcement"]["history"],
        serde_json::json!({"entries":[{"id":rule["id"],"title":"Fixture notice","publishedAt":at}],"notice":null})
    );
    send(&mut channel, &history(9, other["id"].as_str()));
    assert_eq!(
        receive(&mut channel, 2).unwrap()["announcement"]["history"],
        serde_json::json!({"entries":[],"notice":null})
    );
    send(&mut channel, &history(10, rule["id"].as_str()));
    assert_eq!(
        receive(&mut channel, 2).unwrap()["announcement"]["history"]["notice"]["text"],
        "Fixture notice"
    );
    publisher
        .change(
            Change::Remove {
                id: rule["id"].as_str().unwrap().into(),
            },
            &|| Ok(()),
        )
        .unwrap();
    send(&mut channel, &poll(11, None, Some(id)));
    assert_eq!(
        receive(&mut channel, 2).unwrap()["announcement"],
        serde_json::json!({"active":false,"notice":null})
    );
    let nickname = "😀".repeat(32);
    for (sequence, input, accepted) in [
        (12, nickname.as_str(), true),
        (13, "mis\u{200b}leading", false),
        (14, "😀".repeat(33).as_str(), false),
    ] {
        send(
            &mut channel,
            &serde_json::json!({
                "operation":"setnickname", "sequence":sequence, "nickname":input,
            }),
        );
        let reply = receive(&mut channel, 2).unwrap();
        assert_eq!(reply["state"], "nickname");
        assert_eq!(reply["accepted"], accepted);
    }
    send(&mut channel, &command("profile", 15));
    let profile = receive(&mut channel, 2).unwrap();
    assert_eq!(profile["nickname"], nickname);
    assert_eq!(*receive_bytes(&mut channel, 2).unwrap(), *pixels);
    let encrypted_name = fs::read_dir(&directory.0)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("nickname-")
        })
        .unwrap();
    let encrypted = fs::read(encrypted_name).unwrap();
    assert_eq!(encrypted.len(), 2 * (1 + 128 + 9 + 48));
    assert!(
        !encrypted
            .windows(nickname.len())
            .any(|window| window == nickname.as_bytes())
    );
    for (sequence, operation, state) in [(16, "whoami", "logged-in"), (17, "logout", "logged-out")]
    {
        send(
            &mut channel,
            &serde_json::json!({"operation":operation, "sequence":sequence}),
        );
        let response = match receive(&mut channel, 2) {
            Ok(response) => response,
            Err(error) => {
                let (cli, _) = child.finish(Duration::from_secs(2)).unwrap();
                let (service, _) = server.finish(Duration::from_secs(2)).unwrap();
                panic!(
                    "{operation}: {error}. CLI: {}; server: {}",
                    String::from_utf8_lossy(&cli.stderr),
                    String::from_utf8_lossy(&service.stderr)
                );
            }
        };
        assert_eq!(response["state"], state);
        assert_eq!(response["sequence"], sequence);
        assert_eq!(response["id"], current["id"]);
        assert!(response["traffic"]["uploaded"].as_u64().unwrap() > 0);
        assert!(response["traffic"]["downloaded"].as_u64().unwrap() > 0);
        if operation == "whoami" {
            eprintln!("ekdys_account_identity_traffic {}", response["traffic"]);
        }
    }
    let client = end(child, true);
    let server = end(server, true);
    for output in [client, server] {
        assert!(
            !String::from_utf8_lossy(&output.stderr)
                .contains(current["password"].as_str().unwrap())
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires the shipped macOS AccountSession compiled with the synthetic GUI test driver"]
fn actual_macos_account_channel_cli_and_server_verify_password_and_logout() {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    let probe = PathBuf::from(
        std::env::var_os("EKDYS_TEST_ACCOUNT_GUI").expect("explicit GUI test driver"),
    );
    assert!(cli.is_absolute() && probe.is_absolute());
    let pki = pki::Pki::new();
    let directory = Directory::new();
    let current = fixture(&directory);
    let announcement_dir = Directory::new();
    let (announcement, key, publisher) = announcement_store(&announcement_dir);
    publisher
        .change(
            Change::Create {
                style: Style::Dialog,
                text: "Native account test notice".into(),
                trigger: Trigger::FirstConnection,
                at: None,
                recipients: None,
                title: "Native account test notice".into(),
            },
            &|| Ok(()),
        )
        .unwrap();
    for (mode, success) in [
        ("upload", true),
        ("read", false),
        ("read", true),
        ("replace-password", true),
    ] {
        let (server, _supervisor, ready) = server_with_features(
            &directory,
            &current,
            &pki,
            "--serve-user-session",
            true,
            None,
            Some((&announcement, &key)),
        );
        let profile = public_account_profile(&ready, &pki, &pki.pin(1));
        let receipt = inspect_public_profile(&cli, &profile);
        assert_eq!(receipt["passwordOnly"], true);
        let digest = receipt["connectionSha256"].as_str().unwrap();
        let (mut parent, input) = crate::supervision::private_channel();
        parent
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut command = Command::new(&probe);
        command.arg(&cli).arg(mode);
        command.stdin(Stdio::from(OwnedFd::from(input)));
        let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
        let request = Zeroizing::new(serde_json::to_vec(&serde_json::json!({
            "user":current["id"], "profile":profile, "connectionSha256":digest,
            "expectedMailbox": super::super::FIXTURE_MAILBOX,
            "password": if success { current["password"].clone() } else { serde_json::json!("0".repeat(64)) },
        })).unwrap());
        parent.write_all(&request).unwrap();
        drop(request);
        parent.shutdown(std::net::Shutdown::Write).unwrap();
        let output = end(child, success);
        assert!(output.stderr.is_empty());
        let output = end(server, success);
        if !success {
            assert_eq!(output.stderr, b"account_unauthorized\n");
        }
    }
}

#[test]
#[ignore = "requires EKDYS_TEST_CLI built from the same frozen sources; explicit password remote chain"]
fn actual_server_and_cli_password_login_reject_revoke_disconnect_and_recover() {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    assert!(cli.is_absolute() && cli.is_file());
    let pki = pki::Pki::new();
    let scenarios = [
        "legal",
        "password",
        "instance",
        "command",
        "sequence",
        "cipher",
        "configuration",
        "directory",
        "disconnect",
        "recovery",
    ];
    for range in [0..5, 5..10] {
        let directory = Directory::new();
        let current = fixture(&directory);
        let config_dir = directory.0.join("client");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&config_dir)
            .unwrap();
        let config = config_dir.join("servers.enc");
        let mut hash = change(&cli, &config, None, None);
        for scenario in scenarios[range.clone()].iter().copied() {
            let first = scenario == scenarios[range.start];
            let original_users = fs::read(directory.path()).unwrap();
            let (serving, supervisor, ready) = server_mode(&directory, &current, &pki, true);
            let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
            hash = change(
                &cli,
                &config,
                Some(&hash),
                Some(serde_json::json!({
                    "operation":if first {"add"} else {"replace"}, "id":"nas",
                    "origin":format!("https://peer.ekdys.test:{}", address.port()), "address":"127.0.0.1",
                    "certificate":pki.pin(1), "crl_sha256":pki::hash(&pki.crls),
                    "roots":std::str::from_utf8(&pki.root).unwrap(), "crls":std::str::from_utf8(&pki.crls).unwrap(),
                })),
            );
            if first {
                hash = change(
                    &cli,
                    &config,
                    Some(&hash),
                    Some(serde_json::json!({"operation":"default","server":"nas"})),
                );
            }
            let selected_config = fs::read(&config).unwrap();
            let (child, mut channel) = cli_start(&cli, &config, "login-password", Some(&hash));
            send(
                &mut channel,
                &serde_json::json!({
                    "operation":"password",
                    "authority":if scenario=="instance" {serde_json::json!("1".repeat(64))} else {ready["instance"].clone()},
                    "deployment":"a".repeat(64), "user":current["id"],
                    "password":if scenario=="password" {serde_json::json!("0".repeat(64))} else {current["password"].clone()},
                    "chain":std::str::from_utf8(pki.chain(0)).unwrap(), "key":std::str::from_utf8(&pki.key(0)).unwrap(),
                }),
            );
            if matches!(scenario, "password" | "instance") {
                assert!(receive(&mut channel, 2).is_err());
                end(child, false);
                assert_eq!(end(serving, false).stderr, b"account_unauthorized\n");
                assert_eq!(fs::read(directory.path()).unwrap(), original_users);
                continue;
            }
            let identity = receive(&mut channel, 2).unwrap();
            assert_eq!(identity["id"], current["id"]);
            assert_eq!(identity["role"], "user");
            assert_eq!(identity["authentication"], "password");
            assert_eq!(identity["sequence"], 0);
            assert!(
                identity.get("password").is_none() && identity.get("deviceGeneration").is_none()
            );
            if scenario == "configuration" {
                let mut altered = selected_config.clone();
                altered[20] ^= 1;
                fs::write(&config, altered).unwrap();
            }
            if scenario == "directory" {
                fs::write(directory.path(), vec![b'0'; original_users.len()]).unwrap();
            }
            if scenario == "disconnect" {
                drop(channel);
                end(child, false);
                drop(supervisor);
                end(serving, false);
                continue;
            }
            if scenario == "cipher" {
                channel.write_all(&49_u32.to_be_bytes()).unwrap();
                channel.write_all(&[0; 49]).unwrap();
            } else {
                send(
                    &mut channel,
                    &serde_json::json!({
                        "operation":if scenario=="command" {"rotate"} else {"whoami"},
                        "sequence":if scenario=="sequence" {0} else {1},
                    }),
                );
            }
            let success = matches!(scenario, "legal" | "recovery");
            if success {
                assert_eq!(receive(&mut channel, 2).unwrap()["sequence"], 1);
                send(
                    &mut channel,
                    &serde_json::json!({"operation":"logout","sequence":2}),
                );
                assert_eq!(receive(&mut channel, 2).unwrap()["state"], "logged-out");
            } else {
                assert!(receive(&mut channel, 2).is_err());
            }
            let output = end(child, success);
            if scenario == "configuration" {
                assert_eq!(output.stderr, b"server_registry_changed\n");
            }
            if scenario == "cipher" {
                assert_eq!(output.stderr, b"server_channel_authentication\n");
            }
            if matches!(scenario, "command" | "sequence") {
                assert_eq!(output.stderr, b"server_request_invalid\n");
            }
            let server = end(serving, success);
            if scenario == "directory" {
                assert_eq!(server.stderr, b"account_source_changed\n");
            }
            for bytes in [
                &output.stdout,
                &output.stderr,
                &server.stdout,
                &server.stderr,
            ] {
                assert!(
                    !String::from_utf8_lossy(bytes).contains(current["password"].as_str().unwrap())
                );
                assert!(!String::from_utf8_lossy(bytes).contains("cli-device@example.test"));
            }
            fs::write(directory.path(), &original_users).unwrap();
            fs::write(&config, &selected_config).unwrap();
        }
    }
}
