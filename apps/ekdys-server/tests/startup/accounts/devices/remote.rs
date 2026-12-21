//! Both actual executables and an independently held signer. No client dependency.
use super::*;
#[path = "remote/current.rs"]
pub(crate) mod current;
#[path = "remote/mailbox.rs"]
mod mailbox;
use crate::pki;
use current::Supervisor;
use std::{net::SocketAddrV4, path::Path};
#[path = "../../../support/account_cli.rs"]
mod account_cli;
#[path = "remote/client_certificate.rs"]
mod client_certificate;
#[path = "remote/management.rs"]
mod management;
#[path = "remote/password.rs"]
mod password;
#[path = "remote/plugins.rs"]
mod plugins;
#[path = "remote/rotation.rs"]
mod rotation;
#[path = "remote/terminal.rs"]
mod terminal;
use account_cli::{PROFILE, receive_bound, send_bound, send_bytes, start_local};
pub(crate) use account_cli::{change, cli_start, end, receive, receive_bytes, send};

#[cfg(feature = "sqlcipher")]
pub(crate) fn public_management(
    cli: &Path,
    digest: &str,
    request: &serde_json::Value,
    action: &ekdys_peer::account::management::Action,
    success: bool,
) -> Option<serde_json::Value> {
    let profile = ekdys_core::encoding::parse_hex::<32>(digest).unwrap();
    let mut command = Command::new(cli);
    command.args(["server", "manage-public", digest]);
    let (child, mut channel) = start_local(command);
    let send = |channel: &mut UnixStream, value: &serde_json::Value| {
        send_bound(
            channel,
            &mut Zeroizing::new(serde_json::to_vec(value).unwrap()),
            &profile,
        );
    };
    let read = |channel: &mut UnixStream, tag| -> io::Result<serde_json::Value> {
        Ok(serde_json::from_slice(&receive_bound(channel, tag, &profile)?).unwrap())
    };
    send(&mut channel, request);
    if action.changes_state() && success {
        let confirmation = read(&mut channel, 1).unwrap();
        assert_eq!(
            confirmation["action"],
            serde_json::to_value(action).unwrap()
        );
        send(
            &mut channel,
            &serde_json::json!({"confirmation":confirmation["confirmation"]}),
        );
    }
    let response = read(&mut channel, 2);
    end(child, success);
    if success {
        Some(response.unwrap())
    } else {
        assert!(response.is_err());
        None
    }
}
fn enroll(directory: &Directory, current: &mut serde_json::Value) {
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
    let mut session = owner
        .login(
            current["id"].as_str().unwrap(),
            current["password"].as_str().unwrap(),
            Instant::now(),
            &control,
        )
        .unwrap();
    let challenge = owner
        .prepare_device_registration(&mut session, &public_key(), &control)
        .unwrap();
    let signature: [u8; 64] = signer()
        .sign(challenge.message())
        .as_ref()
        .try_into()
        .unwrap();
    let prepared = challenge.prove(&signature).unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    prepared.commit(&hash).unwrap();
    current["recordHash"] = serde_json::json!(hash);
}
fn server(
    directory: &Directory,
    current: &serde_json::Value,
    pki: &pki::Pki,
) -> (ChildOwner, Supervisor, serde_json::Value) {
    server_mode(directory, current, pki, false)
}
fn server_mode(
    directory: &Directory,
    current: &serde_json::Value,
    pki: &pki::Pki,
    password: bool,
) -> (ChildOwner, Supervisor, serde_json::Value) {
    server_for(
        directory,
        current,
        pki,
        if password {
            "--serve-user"
        } else {
            "--serve-device"
        },
    )
}
fn server_for(
    directory: &Directory,
    current: &serde_json::Value,
    pki: &pki::Pki,
    mode: &str,
) -> (ChildOwner, Supervisor, serde_json::Value) {
    server_with_policy(directory, current, pki, mode, None)
}
fn server_with_policy(
    directory: &Directory,
    current: &serde_json::Value,
    pki: &pki::Pki,
    mode: &str,
    policy: Option<&[u8]>,
) -> (ChildOwner, Supervisor, serde_json::Value) {
    server_with_features(directory, current, pki, mode, false, policy, None)
}
fn server_with_features(
    directory: &Directory,
    current: &serde_json::Value,
    pki: &pki::Pki,
    mode: &str,
    password_only: bool,
    policy: Option<&[u8]>,
    announcements: Option<(&Path, &[u8; 32])>,
) -> (ChildOwner, Supervisor, serde_json::Value) {
    let expected = current::expected(directory, current);
    let mut flags = Vec::new();
    if password_only {
        flags.push("--password-only");
    }
    if policy.is_some() {
        flags.push("--plugin-sessions");
    }
    if let Some((path, _)) = announcements {
        flags.extend(["--announcements", path.to_str().unwrap()]);
    }
    let (child, mut channel) = start_with_flags(directory, current, mode, &flags);
    let authority = if mode == "--serve-user-session" {
        // Long-running sessions use the deployment checker budget, including
        // the current-authority check before each released avatar chunk.
        current::activate_with_budget(&mut channel, current, expected, pki, false, 512)
    } else {
        current::activate(&mut channel, current, expected, pki, false)
    };
    if let Some((_, key)) = announcements {
        assert_eq!(line(&mut channel)["state"], "announcement-key-required");
        channel.get_mut().write_all(key).unwrap();
    }
    wire_server_credentials(channel.get_mut(), pki, password_only);
    if let Some(policy) = policy {
        channel.get_mut().write_all(policy).unwrap();
    }
    let address = line(&mut channel);
    (child, Supervisor::new(channel, authority), address)
}
fn wire_server_credentials(channel: &mut UnixStream, pki: &pki::Pki, password_only: bool) {
    channel.write_all(&[127, 0, 0, 1, 0, 0]).unwrap();
    if password_only {
        channel.write_all(&[0; 32]).unwrap();
        channel.write_all(&[127, 0, 0, 1]).unwrap();
        let key = pki.key(1);
        let fields = [pki.chain(1), key.as_slice()];
        for field in fields {
            channel
                .write_all(&(field.len() as u32).to_be_bytes())
                .unwrap();
        }
        for field in fields {
            channel.write_all(field).unwrap();
        }
    } else {
        channel.write_all(&decode_hex(&pki.pin(0))).unwrap();
        pairing(channel, pki, 1);
    }
}

fn server_start(
    directory: &Directory,
    current: &serde_json::Value,
    mode: &str,
) -> (ChildOwner, BufReader<UnixStream>) {
    start_with_policy(directory, current, mode, false)
}
fn start_with_policy(
    directory: &Directory,
    current: &serde_json::Value,
    mode: &str,
    plugin_sessions: bool,
) -> (ChildOwner, BufReader<UnixStream>) {
    let flags = if plugin_sessions {
        &["--plugin-sessions"][..]
    } else {
        &[]
    };
    start_with_flags(directory, current, mode, flags)
}
fn start_with_flags(
    directory: &Directory,
    current: &serde_json::Value,
    mode: &str,
    flags: &[&str],
) -> (ChildOwner, BufReader<UnixStream>) {
    let (mut channel, input) = crate::supervision::private_channel();
    channel
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg(mode)
        .arg(directory.path())
        .arg("a".repeat(64))
        .arg(current["recordHash"].as_str().unwrap())
        .arg(current["id"].as_str().unwrap());
    if mode == "--serve-device" {
        command
            .arg(current["deviceGeneration"].as_str().unwrap_or("1"))
            .arg(public_key());
    }
    command.args(flags);
    command.stdin(Stdio::from(OwnedFd::from(input)));
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    channel.write_all(&[7; 32]).unwrap();
    (child, BufReader::new(channel))
}
fn pairing(channel: &mut UnixStream, pki: &pki::Pki, identity: usize) {
    let fields = [
        &pki.root[..],
        &pki.crls,
        pki.chain(identity),
        &*pki.key(identity),
    ];
    for bytes in fields {
        channel
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .unwrap();
    }
    for bytes in fields {
        channel.write_all(bytes).unwrap();
    }
    channel
        .write_all(&decode_hex(&pki::hash(&pki.crls)))
        .unwrap();
}
#[test]
#[ignore = "requires EKDYS_TEST_CLI built from the same frozen sources; explicit remote chain"]
fn actual_server_and_cli_device_login_encrypted_configuration_failure_and_recovery() {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    assert!(cli.is_absolute() && cli.is_file());
    let pki = pki::Pki::new();
    let package =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/peer-ts");
    let scenarios = [
        "legal",
        "signature",
        "command",
        "sequence",
        "cipher",
        "configuration",
        "directory",
        "disconnect",
        "recovery",
    ];
    for range in [0..4, 4..9] {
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
        for scenario in scenarios[range.clone()].iter().copied() {
            let first = scenario == scenarios[range.start];
            let original_config = fs::read(&config).unwrap();
            let original_users = fs::read(directory.path()).unwrap();
            let (serving, _supervisor, ready) = server(&directory, &current, &pki);
            let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
            hash = change(
                &cli,
                &config,
                Some(&hash),
                Some(serde_json::json!({
                    "operation":if first {"add"} else {"replace"},"id":"nas",
                    "origin":format!("https://peer.ekdys.test:{}",address.port()),"address":"127.0.0.1",
                    "certificate":pki.pin(1),"crl_sha256":pki::hash(&pki.crls),
                    "roots":std::str::from_utf8(&pki.root).unwrap(),"crls":std::str::from_utf8(&pki.crls).unwrap(),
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
            let (child, mut channel) = cli_start(&cli, &config, "login", Some(&hash));
            send(
                &mut channel,
                &serde_json::json!({
                    "operation":"login","package":package,"instance":"movie","authority":ready["instance"],"deployment":"a".repeat(64),"user":current["id"],"generation":"1","device_key":public_key(),
                    "chain":std::str::from_utf8(pki.chain(0)).unwrap(),"key":std::str::from_utf8(&pki.key(0)).unwrap(),
                }),
            );
            let challenge = receive(&mut channel, 1).unwrap();
            let message = decode_hex(challenge["message"].as_str().unwrap());
            assert!(message.starts_with(b"Ekdys remote account device\0\x01"));
            if scenario == "configuration" {
                fs::write(&config, &original_config).unwrap();
            }
            if scenario == "directory" {
                fs::write(directory.path(), vec![b'0'; original_users.len()]).unwrap();
            }
            if scenario == "disconnect" {
                drop(channel);
                end(child, false);
                end(serving, false);
                continue;
            }
            let proof = signer().sign(&message);
            channel
                .write_all(if scenario == "signature" {
                    &[0; 64]
                } else {
                    proof.as_ref()
                })
                .unwrap();
            if matches!(scenario, "signature" | "configuration" | "directory") {
                assert!(receive(&mut channel, 2).is_err());
                let output = end(child, false);
                if scenario == "configuration" {
                    assert_eq!(output.stderr, b"server_registry_changed\n");
                }
                let output = end(serving, false);
                if scenario == "signature" {
                    assert_eq!(output.stderr, b"account_unauthorized\n");
                }
                fs::write(&config, &selected_config).unwrap();
                fs::write(directory.path(), &original_users).unwrap();
                continue;
            }
            let identity = receive(&mut channel, 2).unwrap();
            assert_eq!(identity["id"], current["id"]);
            assert_eq!(identity["role"], "user");
            assert_eq!(identity["sequence"], 0);
            if scenario == "cipher" {
                channel.write_all(&49_u32.to_be_bytes()).unwrap();
                channel.write_all(&[0; 49]).unwrap();
            } else {
                send(
                    &mut channel,
                    &serde_json::json!({"operation":if scenario=="command" {"revoke"} else {"whoami"},"sequence":if scenario=="sequence" {0} else {1}}),
                );
            }
            let success = matches!(scenario, "legal" | "recovery");
            if success {
                assert_eq!(receive(&mut channel, 2).unwrap()["sequence"], 1);
                send(
                    &mut channel,
                    &serde_json::json!({"operation":"logout","sequence":2}),
                );
                let ended = receive(&mut channel, 2).unwrap();
                assert_eq!(ended["state"], "logged-out");
            } else {
                assert!(receive(&mut channel, 2).is_err());
            }
            let output = end(child, success);
            if !success {
                assert_eq!(
                    output.stderr,
                    if scenario == "cipher" {
                        b"server_channel_authentication\n".as_slice()
                    } else {
                        b"server_request_invalid\n".as_slice()
                    }
                );
            }
            end(serving, success);
            assert_eq!(fs::read(directory.path()).unwrap(), original_users);
            assert_eq!(fs::read(&config).unwrap(), selected_config);
        }
    }
}

pub(crate) fn inspect_public_profile(cli: &Path, profile: &str) -> serde_json::Value {
    public_profile_request(cli, profile, false)
}

pub(crate) fn check_public_profile(cli: &Path, profile: &str) -> serde_json::Value {
    public_profile_request(cli, profile, true)
}

fn public_profile_request(cli: &Path, profile: &str, verify: bool) -> serde_json::Value {
    let mut child = crate::supervision::launch(|| {
        Command::new(cli)
            .arg("gui")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
    })
    .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let read = |output: &mut std::process::ChildStdout| {
        let mut length = [0; 4];
        output.read_exact(&mut length).unwrap();
        let length = u32::from_be_bytes(length) as usize;
        assert!((1..=16384).contains(&length));
        let mut bytes = vec![0; length];
        output.read_exact(&mut bytes).unwrap();
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
    };
    let greeting = read(&mut output);
    let mut command = serde_json::json!({
        "operation":"server_profile","sequence":1,"session":greeting["session"],"bytes":profile.len()
    });
    if verify {
        command["expectedOrigin"] =
            serde_json::from_str::<serde_json::Value>(profile).unwrap()["origin"].clone();
    }
    let command = serde_json::to_vec(&command).unwrap();
    input
        .write_all(&(command.len() as u32).to_be_bytes())
        .unwrap();
    input.write_all(&command).unwrap();
    input.write_all(profile.as_bytes()).unwrap();
    input.flush().unwrap();
    let receipt = read(&mut output);
    drop(input);
    assert!(child.wait().unwrap().success());
    receipt
}

fn public_account_profile(ready: &serde_json::Value, pki: &pki::Pki, pin: &str) -> String {
    let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
    serde_json::json!({
        "id": "account", "origin": format!("https://peer.ekdys.test:{}", address.port()),
        "address": "127.0.0.1", "certificate": pin, "crl_sha256": pki::hash(&pki.crls),
        "roots": std::str::from_utf8(&pki.root).unwrap(),
        "crls": std::str::from_utf8(&pki.crls).unwrap(),
        "account_authority": ready["instance"], "account_deployment": "a".repeat(64),
    })
    .to_string()
}
