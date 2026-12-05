//! Actual encrypted self-password rotation and explicit unknown reconciliation.
use super::*;
#[test]
#[ignore = "requires same-source EKDYS_TEST_CLI; explicit password rotation chain"]
fn actual_server_and_cli_password_rotation_rejects_revokes_and_reconciles_lost_delivery() {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    assert!(cli.is_absolute() && cli.is_file());
    let pki = pki::Pki::new();
    let package =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/peer-ts");
    let scenarios = [
        "password",
        "instance",
        "reject",
        "configuration",
        "directory",
        "disconnect",
        "legal",
        "recover",
        "unknown",
    ];
    for range in [0..3, 3..6, 6..7, 7..8, 8..9] {
        let directory = Directory::new();
        let mut current = fixture(&directory);
        enroll(&directory, &mut current);
        let config_dir = directory.0.join("client");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&config_dir)
            .unwrap();
        let config = config_dir.join("servers.enc");
        let mut hash = change(&cli, &config, None, None);
        for (offset, scenario) in scenarios[range.clone()].iter().copied().enumerate() {
            let index = range.start + offset;
            let original = fs::read(directory.path()).unwrap();
            let old_password = current["password"].as_str().unwrap().to_owned();
            let (server, mut supervisor, ready) =
                server_for(&directory, &current, &pki, "--serve-user-password");
            hash = management::configure(&cli, &config, &hash, &pki, &ready, index == range.start);
            let original_config = fs::read(&config).unwrap();
            let (child, mut channel) = cli_start(&cli, &config, "rotate-password", Some(&hash));
            send(
                &mut channel,
                &serde_json::json!({"operation":"rotate-password","package":package,"instance":"movie","authority":if scenario=="instance"{serde_json::json!("1".repeat(64))}else{ready["instance"].clone()},"deployment":"a".repeat(64),"user":current["id"],"password":if scenario=="password"{"0".repeat(64)}else{old_password.clone()},"chain":std::str::from_utf8(pki.chain(0)).unwrap(),"key":std::str::from_utf8(&pki.key(0)).unwrap()}),
            );
            if matches!(scenario, "password" | "instance") {
                assert!(receive(&mut channel, 1).is_err());
                end(child, false);
                assert_eq!(end(server, false).stderr, b"account_unauthorized\n");
                assert_eq!(fs::read(directory.path()).unwrap(), original);
                continue;
            }
            let candidate = receive(&mut channel, 1).unwrap();
            assert_eq!(candidate["state"], "prepared");
            assert_eq!(candidate["revokesAllDevices"], true);
            assert!(candidate.get("password").is_none());
            assert_eq!(line(&mut supervisor), candidate);
            if scenario == "configuration" {
                let mut bytes = original_config.clone();
                bytes[20] ^= 1;
                fs::write(&config, bytes).unwrap();
            }
            if scenario == "directory" {
                fs::write(directory.path(), vec![b'0'; original.len()]).unwrap();
            }
            if scenario == "disconnect" {
                drop(channel);
                end(child, false);
                drop(supervisor);
                end(server, false);
                assert_eq!(fs::read(directory.path()).unwrap(), original);
                continue;
            }
            send(
                &mut channel,
                &serde_json::json!({"operation":"confirm","record_hash":if scenario=="reject"{"0".repeat(64)}else{candidate["recordHash"].as_str().unwrap().to_owned()}}),
            );
            if matches!(scenario, "reject" | "configuration" | "directory") {
                assert!(receive(&mut channel, 2).is_err());
                let output = end(child, false);
                end(server, false);
                if scenario == "reject" {
                    assert_eq!(output.stderr, b"peer_account_rotation_confirmation\n");
                }
                if scenario == "configuration" {
                    assert_eq!(output.stderr, b"server_registry_changed\n");
                }
                if scenario != "directory" {
                    assert_eq!(fs::read(directory.path()).unwrap(), original);
                }
                fs::write(directory.path(), &original).unwrap();
                fs::write(&config, &original_config).unwrap();
                continue;
            }
            if scenario == "unknown" {
                channel.shutdown(std::net::Shutdown::Read).unwrap();
            }
            let committed = line(&mut supervisor);
            assert_eq!(committed["state"], "committed");
            assert_eq!(committed["recordHash"], candidate["recordHash"]);
            assert!(committed.get("password").is_none());
            let next = if scenario == "unknown" {
                assert_eq!(
                    end(child, false).stderr,
                    b"peer_account_password_rotation_unknown\n"
                );
                None
            } else {
                let receipt = receive(&mut channel, 2).unwrap();
                assert_eq!(receipt["id"], current["id"]);
                assert_eq!(receipt["recordHash"], candidate["recordHash"]);
                assert_eq!(receipt["revokesAllDevices"], true);
                assert_ne!(receipt["password"], old_password);
                end(child, true);
                Some(receipt["password"].as_str().unwrap().to_owned())
            };
            let output = end(server, true);
            assert!(output.stdout.is_empty() && output.stderr.is_empty());
            current["recordHash"] = candidate["recordHash"].clone();
            let cancelled = AtomicBool::new(false);
            let control = MailControl::new(Instant::now() + Duration::from_secs(15), &cancelled);
            let mut owner = UserDirectory::open(
                &directory.path(),
                &"a".repeat(64),
                current["recordHash"].as_str().unwrap(),
                UserDirectoryKey::new(Zeroizing::new([7; 32])).unwrap(),
                &control,
            )
            .unwrap();
            assert!(matches!(
                owner.login(
                    current["id"].as_str().unwrap(),
                    &old_password,
                    Instant::now(),
                    &control
                ),
                Err("account_unauthorized")
            ));
            assert!(
                owner
                    .select_device(current["id"].as_str().unwrap(), 1, &public_key(), &control)
                    .is_err()
            );
            if let Some(next) = next {
                let session = owner
                    .login(
                        current["id"].as_str().unwrap(),
                        &next,
                        Instant::now(),
                        &control,
                    )
                    .unwrap();
                session.logout();
                current["password"] = next.into();
            }
            owner.close().unwrap();
            assert_ne!(fs::read(directory.path()).unwrap(), original);
        }
    }
}
