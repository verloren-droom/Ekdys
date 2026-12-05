//! Actual encrypted CLI/server enrollment, revocation, unknown and recovery.
use super::*;
pub(super) fn configure(
    cli: &Path,
    config: &Path,
    hash: &str,
    pki: &pki::Pki,
    ready: &serde_json::Value,
    first: bool,
) -> String {
    let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
    let hash = change(
        cli,
        config,
        Some(hash),
        Some(serde_json::json!({
            "operation":if first{"add"}else{"replace"},"id":"nas",
            "origin":format!("https://peer.ekdys.test:{}",address.port()),"address":"127.0.0.1",
            "certificate":pki.pin(1),"crl_sha256":pki::hash(&pki.crls),
            "roots":std::str::from_utf8(&pki.root).unwrap(),"crls":std::str::from_utf8(&pki.crls).unwrap(),
        })),
    );
    if first {
        change(
            cli,
            config,
            Some(&hash),
            Some(serde_json::json!({"operation":"default","server":"nas"})),
        )
    } else {
        hash
    }
}
fn device_login(
    cli: &Path,
    directory: &Directory,
    current: &serde_json::Value,
    config: &Path,
    hash: &str,
    pki: &pki::Pki,
) -> String {
    let (server, _supervisor, ready) = server_for(directory, current, pki, "--serve-device");
    let hash = configure(cli, config, hash, pki, &ready, false);
    let (child, mut channel) = cli_start(cli, config, "login", Some(&hash));
    let package =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/peer-ts");
    send(
        &mut channel,
        &serde_json::json!({"operation":"login","package":package,"instance":"movie",
        "authority":ready["instance"],"deployment":"a".repeat(64),"user":current["id"],
        "generation":current["deviceGeneration"],"device_key":public_key(),
        "chain":std::str::from_utf8(pki.chain(0)).unwrap(),"key":std::str::from_utf8(&pki.key(0)).unwrap(),}),
    );
    let challenge = receive(&mut channel, 1).unwrap();
    let message = decode_hex(challenge["message"].as_str().unwrap());
    channel.write_all(signer().sign(&message).as_ref()).unwrap();
    assert_eq!(receive(&mut channel, 2).unwrap()["role"], "user");
    send(
        &mut channel,
        &serde_json::json!({"operation":"logout","sequence":1}),
    );
    assert_eq!(receive(&mut channel, 2).unwrap()["state"], "logged-out");
    end(child, true);
    end(server, true);
    hash
}
#[test]
#[ignore = "requires EKDYS_TEST_CLI from the same sources; explicit remote device management"]
fn actual_server_and_cli_remote_device_management_rejects_recovers_and_reconciles_unknown() {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    assert!(cli.is_absolute() && cli.is_file());
    let pki = pki::Pki::new();
    let package =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/peer-ts");
    let scenarios = [
        "signature",
        "local-proof",
        "reject",
        "configuration",
        "directory",
        "disconnect",
        "register",
        "revoke",
        "reenroll",
        "unknown",
        "recover",
    ];
    for range in [0..6, 6..11] {
        let directory = Directory::new();
        let mut current = fixture(&directory);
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
            let (server, mut supervisor, ready) =
                server_for(&directory, &current, &pki, "--serve-user-devices");
            hash = configure(&cli, &config, &hash, &pki, &ready, index == range.start);
            let original_config = fs::read(&config).unwrap();
            let (child, mut channel) = cli_start(&cli, &config, "devices", Some(&hash));
            let revoke = matches!(scenario, "revoke" | "unknown");
            let mut request = serde_json::json!({"operation":if revoke{"revoke-device"}else{"register-device"},
            "package":package,"instance":"movie","authority":ready["instance"],"deployment":"a".repeat(64),"user":current["id"],
            "password":current["password"],"chain":std::str::from_utf8(pki.chain(0)).unwrap(),"key":std::str::from_utf8(&pki.key(0)).unwrap(),});
            if revoke {
                request["device_generation"] = current["deviceGeneration"].clone();
            } else {
                request["device_public_key"] = public_key().into();
            }
            send(&mut channel, &request);
            if !revoke {
                let challenge = receive(&mut channel, 1).unwrap();
                assert_eq!(challenge["state"], "device-proof");
                let message = decode_hex(challenge["message"].as_str().unwrap());
                assert!(message.starts_with(b"Ekdys remote device enrollment\0\x01"));
                let proof = if scenario == "signature" {
                    vec![0; 64]
                } else if scenario == "local-proof" {
                    let offset = b"Ekdys remote device enrollment\0\x01".len() + 120;
                    signer()
                        .sign(&message[offset..message.len() - 32])
                        .as_ref()
                        .to_vec()
                } else {
                    signer().sign(&message).as_ref().to_vec()
                };
                send(
                    &mut channel,
                    &serde_json::json!({"operation":"device-proof","signature":hex(&proof)}),
                );
                if matches!(scenario, "signature" | "local-proof") {
                    assert!(receive(&mut channel, 1).is_err());
                    end(child, false);
                    assert_eq!(end(server, false).stderr, b"account_unauthorized\n");
                    assert_eq!(fs::read(directory.path()).unwrap(), original);
                    continue;
                }
            }
            let candidate = receive(&mut channel, 1).unwrap();
            assert_eq!(candidate["state"], "prepared");
            let observed = line(&mut supervisor);
            assert_eq!(observed, candidate);
            let candidate_hash = candidate["recordHash"].as_str().unwrap().to_owned();
            if scenario == "configuration" {
                let mut altered = original_config.clone();
                altered[20] ^= 1;
                fs::write(&config, altered).unwrap();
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
                &serde_json::json!({"operation":"confirm","record_hash":if scenario=="reject"{"0".repeat(64)}else{candidate_hash.clone()}}),
            );
            if matches!(scenario, "reject" | "configuration" | "directory") {
                assert!(receive(&mut channel, 2).is_err());
                let output = end(child, false);
                end(server, false);
                if scenario == "reject" {
                    assert_eq!(output.stderr, b"peer_account_device_confirmation\n");
                }
                if scenario == "configuration" {
                    assert_eq!(output.stderr, b"server_registry_changed\n");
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
            if scenario == "unknown" {
                assert_eq!(
                    end(child, false).stderr,
                    b"peer_account_device_change_unknown\n"
                );
            } else {
                assert_eq!(receive(&mut channel, 2).unwrap(), committed);
                end(child, true);
            }
            let output = end(server, true);
            assert!(output.stdout.is_empty());
            current["recordHash"] = candidate_hash.into();
            current["deviceGeneration"] = candidate["deviceGeneration"].clone();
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
            let device = owner.select_device(
                current["id"].as_str().unwrap(),
                current["deviceGeneration"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap(),
                &public_key(),
                &control,
            );
            assert_eq!(device.is_ok(), !revoke);
            owner.close().unwrap();
            assert_ne!(fs::read(directory.path()).unwrap(), original);
            if !revoke {
                hash = device_login(&cli, &directory, &current, &config, &hash, &pki);
            }
        }
        if range.start == 6 {
            assert_eq!(current["deviceGeneration"], "3");
        }
    }
}
