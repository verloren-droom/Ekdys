//! Account certificate policy with real server, CLI, TLS and administrator processes.
use super::*;
use crate::accounts::management;

fn cli() -> PathBuf {
    let path = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    assert!(path.is_absolute() && path.is_file());
    path
}

fn configure_endpoint(
    cli: &Path,
    directory: &Directory,
    ready: &serde_json::Value,
    pki: &pki::Pki,
    pin: &str,
) -> (PathBuf, String) {
    let folder = directory.0.join("client");
    fs::DirBuilder::new().mode(0o700).create(&folder).unwrap();
    let config = folder.join("servers.enc");
    let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
    let hash = change(cli, &config, None, None);
    let hash = change(
        cli,
        &config,
        Some(&hash),
        Some(serde_json::json!({
            "operation":"add", "id":"account", "origin":format!("https://peer.ekdys.test:{}", address.port()),
            "address":"127.0.0.1", "certificate":pin, "crl_sha256":pki::hash(&pki.crls),
            "roots":std::str::from_utf8(&pki.root).unwrap(), "crls":std::str::from_utf8(&pki.crls).unwrap(),
        })),
    );
    let hash = change(
        cli,
        &config,
        Some(&hash),
        Some(serde_json::json!({
            "operation":"default", "server":"account",
        })),
    );
    (config, hash)
}

#[derive(Clone, Copy)]
enum Attempt {
    Correct,
    WrongPassword,
    WrongPin,
    WrongMode,
    PublicProfile,
}

fn connect(
    cli: &Path,
    directory: &Directory,
    account: &serde_json::Value,
    pki: &pki::Pki,
    (live, flags): (bool, &[&str]),
    attempt: Attempt,
) {
    let password_only = flags.contains(&"--password-only");
    let expected = current::expected(directory, account);
    let mode = if live {
        "--serve-user-session"
    } else {
        "--serve-user"
    };
    let (server, mut control) = start_with_flags(directory, account, mode, flags);
    let authority = current::activate_with_budget(&mut control, account, expected, pki, false, 512);
    wire_server_credentials(control.get_mut(), pki, password_only);
    let ready = line(&mut control);
    let _supervisor = Supervisor::new(control, authority);
    let pin = pki.pin(if matches!(attempt, Attempt::WrongPin) {
        2
    } else {
        1
    });
    let (client, mut channel, request, binding) = if matches!(attempt, Attempt::PublicProfile) {
        let profile = public_account_profile(&ready, pki, &pin);
        let receipt = inspect_public_profile(cli, &profile);
        let digest = receipt["connectionSha256"].as_str().unwrap();
        let (mut channel, input) = crate::supervision::private_channel();
        channel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut command = Command::new(cli);
        command
            .args(["server", "connect-public-account", digest])
            .stdin(Stdio::from(OwnedFd::from(input)));
        let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
        channel.write_all(&[9; 32]).unwrap();
        (
            child,
            channel,
            serde_json::json!({"user":account["id"],"password":account["password"],
            "profile":profile,"connectionSha256":digest}),
            ekdys_core::encoding::parse_hex(digest).unwrap(),
        )
    } else {
        let (record, hash) = configure_endpoint(cli, directory, &ready, pki, &pin);
        let cli_mode = if live {
            "connect-account"
        } else {
            "login-password"
        };
        let (client, channel) = cli_start(cli, &record, cli_mode, Some(&hash));
        let mut request = serde_json::json!({
            "operation":"password", "authority":ready["instance"], "deployment":"a".repeat(64),
            "user":account["id"], "password": if matches!(attempt, Attempt::WrongPassword) {
                serde_json::Value::String("0".repeat(64))
            } else { account["password"].clone() },
        });
        if password_only == matches!(attempt, Attempt::WrongMode) {
            request["chain"] = std::str::from_utf8(pki.chain(0)).unwrap().into();
            request["key"] = std::str::from_utf8(&pki.key(0)).unwrap().into();
        }
        (client, channel, request, PROFILE)
    };
    let send = |channel: &mut UnixStream, value: &serde_json::Value| {
        let mut bytes = Zeroizing::new(serde_json::to_vec(value).unwrap());
        send_bound(channel, &mut bytes, &binding);
    };
    let receive = |channel: &mut UnixStream| -> io::Result<serde_json::Value> {
        Ok(serde_json::from_slice(&receive_bound(channel, 2, &binding)?).unwrap())
    };
    send(&mut channel, &request);
    let result = receive(&mut channel);
    let success = matches!(attempt, Attempt::Correct | Attempt::PublicProfile);
    if success {
        assert_eq!(result.unwrap()["id"], account["id"]);
        send(
            &mut channel,
            &serde_json::json!({"operation":"whoami", "sequence":1}),
        );
        assert_eq!(receive(&mut channel).unwrap()["state"], "logged-in");
        send(
            &mut channel,
            &serde_json::json!({"operation":"logout", "sequence":2}),
        );
        assert_eq!(receive(&mut channel).unwrap()["state"], "logged-out");
    } else {
        assert!(result.is_err());
    }
    end(client, success);
    let result = end(server, success);
    if matches!(attempt, Attempt::WrongPassword) {
        assert_eq!(result.stderr, b"account_unauthorized\n");
    }
}

#[test]
#[ignore = "requires EKDYS_TEST_CLI built from the same sources"]
fn actual_optional_client_certificate_checks_both_policies() {
    let cli = cli();
    let pki = pki::Pki::new();
    for (live, flags, attempt) in [
        (false, &["--password-only"][..], Attempt::Correct),
        (true, &["--password-only"][..], Attempt::Correct),
        (true, &["--password-only"][..], Attempt::PublicProfile),
        (true, &["--password-only"][..], Attempt::WrongPassword),
        (true, &["--password-only"][..], Attempt::WrongPin),
        (true, &["--password-only"][..], Attempt::WrongMode),
        (true, &[][..], Attempt::WrongMode),
        (true, &[][..], Attempt::Correct),
    ] {
        let directory = Directory::new();
        let account = fixture(&directory);
        connect(&cli, &directory, &account, &pki, (live, flags), attempt);
    }
    let directory = Directory::new();
    let account = fixture(&directory);
    let (server, _control) = start_with_flags(
        &directory,
        &account,
        "--serve-user-session",
        &["--password-only", "--approved-client"],
    );
    assert_eq!(end(server, false).stderr, b"account_input_invalid\n");
}

#[test]
#[ignore = "requires EKDYS_TEST_CLI built from the same sources"]
fn public_login_reconnects_after_exit_and_revokes_on_logout() {
    let cli = cli();
    let pki = pki::Pki::new();
    let directory = Directory::new();
    let account = fixture(&directory);
    let expected = current::expected(&directory, &account);
    let (server, mut control) = start_with_flags(
        &directory,
        &account,
        "--serve-user-session",
        &["--password-only", "--reconnect"],
    );
    let authority =
        current::activate_with_budget(&mut control, &account, expected, &pki, false, 512);
    wire_server_credentials(control.get_mut(), &pki, true);
    let ready = line(&mut control);
    let supervisor = Supervisor::new(control, authority);
    let profile = public_account_profile(&ready, &pki, &pki.pin(1));
    let receipt = check_public_profile(&cli, &profile);
    let digest = receipt["connectionSha256"].as_str().unwrap();
    assert_eq!(receipt["status"], "server_profile");
    let mut forged = ready.clone();
    forged["instance"] = "b".repeat(64).into();
    let wrong_profile = public_account_profile(&forged, &pki, &pki.pin(1));
    assert_eq!(
        check_public_profile(&cli, &wrong_profile)["status"],
        "error"
    );
    let binding = ekdys_core::encoding::parse_hex(digest).unwrap();
    let remember = "c".repeat(64);
    let connect = |authentication: serde_json::Value, logout: bool, success: bool| {
        let mut command = Command::new(&cli);
        command.args(["server", "connect-public-account", digest]);
        let (child, mut channel) = start_local(command);
        let send = |channel: &mut UnixStream, value: serde_json::Value| {
            send_bound(
                channel,
                &mut Zeroizing::new(serde_json::to_vec(&value).unwrap()),
                &binding,
            );
        };
        let mut request = serde_json::json!({
            "user": account["id"], "profile": profile, "connectionSha256": digest,
        });
        request
            .as_object_mut()
            .unwrap()
            .extend(authentication.as_object().unwrap().clone());
        send(&mut channel, request);
        let receive = |channel: &mut UnixStream| {
            receive_bound(channel, 2, &binding)
                .map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).unwrap())
        };
        if success {
            assert_eq!(receive(&mut channel).unwrap()["id"], account["id"]);
            if logout {
                send(
                    &mut channel,
                    serde_json::json!({"operation":"logout","sequence":1}),
                );
                assert_eq!(receive(&mut channel).unwrap()["state"], "logged-out");
            }
        } else {
            assert!(receive(&mut channel).is_err());
        }
        drop(channel);
        end(child, success && logout);
    };
    connect(
        serde_json::json!({"password":account["password"],"remember":remember}),
        false,
        true,
    );
    connect(serde_json::json!({"resume":"d".repeat(64)}), false, false);
    connect(serde_json::json!({"resume":remember}), true, true);
    connect(serde_json::json!({"resume":remember}), false, false);
    supervisor
        .get_ref()
        .shutdown(std::net::Shutdown::Both)
        .unwrap();
    end(server, true);
    drop(supervisor);
}

#[test]
#[ignore = "requires EKDYS_TEST_CLI built from the same sources"]
fn actual_pending_certificate_needs_matching_admin_decision_before_login() {
    let pki = pki::Pki::new();
    let cli = cli();
    let directory = Directory::new();
    let mut account = fixture(&directory);
    let fingerprint = pki.pin(0);
    let (process, mut channel) = super::super::start(&directory, &account, None);
    assert_eq!(line(&mut channel)["id"], account["id"]);
    channel.get_mut().write_all(&[7]).unwrap();
    channel
        .get_mut()
        .write_all(&decode_hex(&fingerprint))
        .unwrap();
    let pending = line(&mut channel);
    assert_eq!(pending["deviceGeneration"], "1");
    management::confirm(&mut channel, pending["recordHash"].as_str().unwrap());
    assert_eq!(line(&mut channel)["recordHash"], pending["recordHash"]);
    assert!(
        super::super::finish(process, channel, account["password"].as_str().unwrap())
            .status
            .success()
    );
    account["recordHash"] = pending["recordHash"].clone();

    let (process, mut channel) = super::super::start(&directory, &account, None);
    assert_eq!(line(&mut channel)["id"], account["id"]);
    channel.get_mut().write_all(&[8]).unwrap();
    channel
        .get_mut()
        .write_all(&decode_hex(&fingerprint))
        .unwrap();
    assert_eq!(
        line(&mut channel),
        serde_json::json!({"state":"pending", "deviceGeneration":"1"})
    );
    channel.get_mut().write_all(&[2]).unwrap();
    assert!(
        super::super::finish(process, channel, account["password"].as_str().unwrap())
            .status
            .success()
    );

    let expected = current::expected(&directory, &account);
    let (server, mut control) = start_with_flags(
        &directory,
        &account,
        "--serve-user-session",
        &["--approved-client"],
    );
    let authority = current::activate(&mut control, &account, expected, &pki, false);
    wire_server_credentials(control.get_mut(), &pki, false);
    let _supervisor = Supervisor::new(control, authority);
    assert_eq!(
        end(server, false).stderr,
        b"user_client_approval_required\n"
    );

    let admin = Directory::new();
    let administrator = management::administrator(&admin);
    let hash = account["recordHash"].as_str().unwrap();
    let id = account["id"].as_str().unwrap();
    let (process, channel) = management::start(
        &admin,
        &administrator,
        &directory,
        "--decide-client-certificate",
        &[hash, id, "2", &fingerprint, "approve"],
    );
    let result = super::super::finish(
        process,
        channel,
        administrator["password"].as_str().unwrap(),
    );
    assert_eq!(result.stderr, b"user_client_request_not_pending\n");
    let (process, mut channel) = management::start(
        &admin,
        &administrator,
        &directory,
        "--decide-client-certificate",
        &[hash, id, "1", &fingerprint, "approve"],
    );
    let approved = line(&mut channel);
    management::confirm(&mut channel, approved["recordHash"].as_str().unwrap());
    assert_eq!(line(&mut channel), approved);
    let result = super::super::finish(
        process,
        channel,
        administrator["password"].as_str().unwrap(),
    );
    assert_eq!(result.stdout, b"client_certificate_approved\n");
    assert!(result.status.success());
    account["recordHash"] = approved["recordHash"].clone();
    connect(
        &cli,
        &directory,
        &account,
        &pki,
        (true, &["--approved-client"]),
        Attempt::Correct,
    );
}
