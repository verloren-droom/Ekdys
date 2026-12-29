use super::{
    registration_fixture::{RegistrationFixture, pending_registration},
    *,
};
use ekdys_server::accounts::{
    mail::MailControl,
    users::{UserDirectory, UserDirectoryKey},
};
use std::io::Read;

#[test]
#[ignore = "requires same-source CLI, worker and built chat packages"]
fn standalone_server_dispatches_password_account_requests_to_its_chat_application() {
    standalone_chat(false, None);
}

#[test]
#[ignore = "requires same-source CLI, worker and built chat packages"]
fn chat_registration_shares_the_directory_and_admits_authenticated_accounts() {
    standalone_chat(true, None);
}

#[test]
#[ignore = "requires same-source CLI, worker and built chat packages"]
fn chat_plugin_api_returns_group_overview_in_one_read() {
    standalone_chat(false, Some("group-overview"));
}

#[test]
#[ignore = "requires same-source CLI, worker and built chat packages"]
fn chat_plugin_api_reads_group_and_direct_unread_counts_with_one_scope() {
    standalone_chat(false, Some("unread-by-key"));
}

const API_GROUP: &str = "ffffffffffffffffffffffffffffffff";

fn standalone_chat(registration: bool, api_operation: Option<&str>) {
    let cli = selected_path("EKDYS_TEST_CLI");
    let worker = selected_path("EKDYS_STORAGE_TEST_WORKER");
    let server_package = selected_path("EKDYS_TEST_CHAT_SERVER");
    let client_package = selected_path("EKDYS_TEST_CHAT_CLIENT");
    let server = ekdys_package::Package::read(&server_package).unwrap();
    let package = ekdys_package::Package::read(&client_package).unwrap();
    let consumer_path = api_operation.map(|operation| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../plugins/chat-ts/examples/{operation}"))
    });
    let consumer = consumer_path
        .as_ref()
        .map(|path| ekdys_package::Package::read(path).unwrap());
    let plugin_api = consumer.is_some();
    let gui_probe =
        std::env::var_os("EKDYS_TEST_ACCOUNT_GUI_PROBE").filter(|_| !registration && !plugin_api);
    let api_scope = consumer
        .as_ref()
        .map(|package| package.manifest().permissions[0].scope.as_str());
    let accounts = crate::accounts::Directory::new();
    let alice = crate::accounts::devices::fixture(&accounts);
    let cancelled = AtomicBool::new(false);
    let creating = MailControl::new(Instant::now() + Duration::from_secs(15), &cancelled);
    let mut directory = UserDirectory::open(
        &accounts.path(),
        &"a".repeat(64),
        alice["recordHash"].as_str().unwrap(),
        UserDirectoryKey::new(Zeroizing::new([7; 32])).unwrap(),
        &creating,
    )
    .unwrap();
    let bob = crate::accounts::devices::activate_fixture(
        &mut directory,
        "chat-bob@example.test",
        &creating,
    );
    directory.close().unwrap();
    let users = [&alice, &bob].map(|credentials| credentials["id"].as_str().unwrap());
    // With registration enabled, Bob is a current ordinary account outside the
    // signed application's fixed subject list. The plugin must use his own identity.
    let (deployment, reference) = chat_deployment(
        &server,
        if registration { &users[..1] } else { &users },
        consumer.as_ref(),
    );
    let (manifest, hash) = current_manifest(chat_control_files(&deployment, &reference.0));
    let mut args = chat_service_plan(
        &deployment,
        &reference,
        (1, &hash, 60),
        &worker,
        &server_package,
    );
    if let Some(consumer_path) = consumer_path {
        args.push(consumer_path.to_str().unwrap().into());
    }
    let digest = hex(package.sha256());
    args.splice(
        0..0,
        [
            "--plugin-account".into(),
            accounts.path().to_str().unwrap().into(),
            "a".repeat(64),
            bob["recordHash"].as_str().unwrap().into(),
            digest.clone(),
            "chat".into(),
        ],
    );
    let pki = pki::Pki::new();
    let mail = registration.then(|| RegistrationFixture::new(&pki));
    if let Some(mail) = &mail {
        args.splice(6..6, mail.arguments());
    }
    let files_state = crate::accounts::Directory::new();
    let users_state = crate::accounts::Directory::new();
    let (mut local, child_end) = crate::supervision::private_channel();
    local
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .args(args)
        .stdin(Stdio::from(OwnedFd::from(child_end)))
        .env("EKDYS_SERVER_PORT", "0");
    let mut child = ChildOwner::spawn_with_stdout_limit(
        command,
        OutputMode::Capture,
        OutputMode::Capture,
        16_384,
    )
    .unwrap();
    let mut offset = 0;
    let read = |owner: &mut ChildOwner, offset: &mut usize| {
        owner
            .stdout_line_after(offset, Instant::now() + Duration::from_secs(8))
            .unwrap()
            .map(|line| String::from_utf8(line).unwrap().trim_end().to_owned())
            .unwrap_or_else(|| {
                panic!(
                    "server exited: {}",
                    String::from_utf8_lossy(owner.captured_stderr())
                )
            })
    };
    local.write_all(&[7; 32]).unwrap();
    let activation: Value = serde_json::from_str(&read(&mut child, &mut offset)).unwrap();
    assert_eq!(activation["state"], "activation-required");
    let instance = activation["instance"].as_str().unwrap().to_owned();
    let selected = Selection {
        deployment: [0xaa; 32],
        instance: decode(&instance).try_into().unwrap(),
        revision: activation["currentRevision"].as_u64().unwrap(),
        hash: decode(activation["currentHash"].as_str().unwrap())
            .try_into()
            .unwrap(),
    };
    let _users = Current::serve(
        Authority::initialize(
            &users_state.path(),
            selected,
            Zeroizing::new([53; 32]),
            &|| Ok(()),
        )
        .unwrap(),
        &pki,
    );
    let local = &mut local;
    local.write_all(&_users.material).unwrap();
    local.write_all(&[1]).unwrap();
    local
        .write_all(&ekdys_peer::account::plugins::open_payload(
            package.sha256(),
            gui_probe.is_some(),
        ))
        .unwrap();
    local
        .write_all(&[127, 0, 0, 1, 0, 0, 127, 0, 0, 1])
        .unwrap();
    let chain = pki.chain(1);
    let key = pki.key(1);
    for piece in [chain, &*key] {
        local
            .write_all(&(piece.len() as u32).to_be_bytes())
            .unwrap();
    }
    local.write_all(chain).unwrap();
    local.write_all(&key).unwrap();
    let _mail_current = mail.as_ref().map(|mail| {
        assert_eq!(
            read(&mut child, &mut offset),
            r#"{"state":"registration-approval-key-required"}"#
        );
        local.write_all(mail.keys()).unwrap();
        let offer: Value = serde_json::from_str(&read(&mut child, &mut offset)).unwrap();
        let current = mail.authority(&offer, &pki);
        local.write_all(&current.material).unwrap();
        local.write_all(&[0, 0]).unwrap();
        current
    });

    frame(local, &manifest);
    let activation: Value = serde_json::from_str(&read(&mut child, &mut offset)).unwrap();
    let _files = Current::serve(
        Authority::initialize(
            &files_state.path(),
            selection(&activation, &hash, 1),
            Zeroizing::new([52; 32]),
            &|| Ok(()),
        )
        .unwrap(),
        &pki,
    );
    local.write_all(&_files.material).unwrap();

    assert_eq!(read(&mut child, &mut offset), "authorization_key_required");
    local.write_all(&KEY).unwrap();
    let challenge = read(&mut child, &mut offset);
    let signature = ekdys_server::authorization::control::sign_control(
        &ADMINISTRATOR_SEED,
        challenge.strip_prefix("control_challenge ").unwrap(),
    )
    .unwrap();
    writeln!(local, "authenticate {}", signature.signature).unwrap();
    assert_eq!(read(&mut child, &mut offset), "control_authenticated");
    let ready: Value = serde_json::from_str(&read(&mut child, &mut offset)).unwrap();
    assert_eq!(ready["state"], "account-plugins-ready");
    let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
    assert!(address.ip().is_loopback());
    let registration_address = if registration {
        let registration: SocketAddrV4 = ready["registrationAddress"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(address.ip(), registration.ip());
        assert_ne!(address.port(), registration.port());
        Some(registration)
    } else {
        assert!(ready.get("registrationAddress").is_none());
        None
    };
    assert!(read(&mut child, &mut offset).starts_with("ready localhost:"));
    if let Some(registration) = registration_address {
        use ekdys_peer::{
            PasswordClient, Revocations,
            account::{live, services},
        };
        let tls = PasswordClient::new(
            &pki.pin(1),
            &pki.root,
            Revocations::new(&pki::hash(&pki.crls), &pki.crls).unwrap(),
            true,
        )
        .unwrap();
        for include_policy in [true, false] {
            let lifetime = live::Lifetime::new(Instant::now());
            let control = Control::for_live(&lifetime, &|| false);
            let routes = tls
                .converse(address, "peer.ekdys.test", &control, |wire| {
                    services::discover(
                        wire,
                        &decode(&instance).try_into().unwrap(),
                        &[0xaa; 32],
                        address.port(),
                        include_policy,
                    )
                })
                .unwrap();
            let route = routes.registration.unwrap();
            assert_eq!(route.port, registration.port());
            assert_eq!(route.authority, instance);
            assert_eq!(route.approval_required, include_policy.then_some(true));
            assert!(routes.administrator.is_none());
        }
    }

    let approve =
        |permission: &str, child: &mut ChildOwner, offset: &mut usize, local: &mut UnixStream| {
            writeln!(local, "approve {permission}").unwrap();
            let consent = read(child, offset);
            assert!(consent.starts_with("consent "));
            if permission == "extension invoke" {
                assert!(consent.contains(api_scope.unwrap()));
            }
            local.write_all(b"yes\n").unwrap();
            let candidate = read(child, offset);
            writeln!(
                local,
                "commit authorization {}",
                candidate.split_ascii_whitespace().nth(2).unwrap()
            )
            .unwrap();
            assert_eq!(read(child, offset), "control_ok");
        };
    for permission in ["app", "storage read", "storage write"] {
        approve(permission, &mut child, &mut offset, local);
    }
    local.write_all(b"open storage\n").unwrap();
    assert_eq!(read(&mut child, &mut offset), "storage_root_required");
    local.write_all(&STORAGE_ROOT).unwrap();
    assert_eq!(read(&mut child, &mut offset), "control_ok");

    let config = accounts.path().with_file_name("client");
    fs::DirBuilder::new().mode(0o700).create(&config).unwrap();
    let registry = config.join("servers.enc");
    let initial = client::change(&cli, &registry, None, None);
    let added = client::change(
        &cli,
        &registry,
        Some(&initial),
        Some(json!({
            "operation":"add", "id":"chat", "origin":format!("https://peer.ekdys.test:{}", address.port()),
            "address":"127.0.0.1", "certificate":pki.pin(1), "crl_sha256":pki::hash(&pki.crls),
            "roots":std::str::from_utf8(&pki.root).unwrap(), "crls":std::str::from_utf8(&pki.crls).unwrap(),
        })),
    );
    let hash = client::change(
        &cli,
        &registry,
        Some(&added),
        Some(json!({"operation":"default","server":"chat"})),
    );
    let message = "Synthetic process chat";
    let mut committed_time = None;
    for (step, credentials) in [&alice, &bob, &alice, &bob].into_iter().enumerate() {
        let (process, mut channel) =
            client::cli_start(&cli, &registry, "connect-account", Some(&hash));
        client::send(
            &mut channel,
            &json!({
                "operation":"password", "authority":instance, "deployment":"a".repeat(64),
                "user":credentials["id"], "password":credentials["password"],
            }),
        );
        let identity = client::receive(&mut channel, 2).unwrap();
        assert_eq!(identity["state"], "logged-in");
        assert_eq!(identity["id"], credentials["id"]);
        if step == 0
            && let Some(address) = registration_address
        {
            pending_registration(&pki, address, &instance);
        }
        let mut sequence = 0;
        let mut request = |mut fields: Value, expected: &str| {
            sequence += 1;
            fields["sequence"] = sequence.into();
            client::send(&mut channel, &fields);
            let reply = client::receive(&mut channel, 2).unwrap();
            assert_eq!(reply["sequence"], sequence);
            assert_eq!(reply["state"], expected, "step {step}: {reply}");
            reply
        };
        let opened = request(
            json!({
                "operation":"pluginopen", "package":client_package, "sha256":digest,
                "widgetId":1, "background":false,
            }),
            "plugin-open",
        );
        let mut call = |value: Value, expected: &str| {
            let reply = request(
                json!({"operation":"plugincall", "plugin":package.manifest().name,
                "lease":opened["lease"], "widgetId":1, "value":if let Some(encoded) = value.as_str() {
                    encoded.to_owned()
                } else { value.to_string() }}),
                expected,
            );
            reply["value"]
                .as_str()
                .map_or(Value::Null, |body| ekdys_core::parse_json(body).unwrap())
        };
        let list = || json!({"operation":"friend_list","after":null});
        let peer = users[1 - step % 2];
        let account_names = |id: &str| json!({id:format!("User-{}", &id[5..13])});
        let api_request = |fields: Value| Value::String(format!("api {fields}"));
        let selection_for = |input: Value| {
            let id = &consumer.as_ref().unwrap().manifest().name;
            json!({"consumer":id,"scope":api_scope.unwrap(),"input":input})
        };
        let conversation_count = api_operation == Some("unread-by-key");
        let selection = || {
            selection_for(if conversation_count {
                json!({"key":format!("group:{API_GROUP}")})
            } else {
                json!({"group":API_GROUP})
            })
        };
        let direct_count = || {
            api_request(selection_for(json!({
                "key":format!("peer:{}", peer.strip_prefix("user:").unwrap())
            })))
        };
        let projection = if conversation_count {
            json!({"count":"0"})
        } else {
            json!({"name":"Synthetic API group","role":"owner","count":"0"})
        };
        if registration && step == 1 {
            assert_eq!(
                call(json!({"operation":"account_list"}), "plugin-rejected"),
                Value::Null,
            );
        }
        match step {
            0 => {
                call(list(), "plugin-rejected");
                local.write_all(b"start app\n").unwrap();
                assert_eq!(read(&mut child, &mut offset), "control_ok");
                assert_eq!(
                    call(
                        json!({"operation":"friend_request","peer":peer}),
                        "plugin-committed"
                    ),
                    json!({"status":"outgoing","invitation":1,"accountNames":account_names(peer)})
                );
                if plugin_api {
                    call(
                        json!({"operation":"group_create","group":API_GROUP,"name":"Synthetic API group"}),
                        "plugin-committed",
                    );
                    assert_eq!(
                        call(api_request(selection()), "plugin-rejected"),
                        Value::Null
                    );
                    approve("extension invoke", &mut child, &mut offset, local);
                    local.write_all(b"start extension\n").unwrap();
                    assert_eq!(read(&mut child, &mut offset), "control_ok");
                    assert_eq!(call(api_request(selection()), "plugin-read"), projection);
                    let mut invalid = selection();
                    invalid["scope"] = json!("api:dev.ekdys.chat-ts/conversation/1/history");
                    assert_eq!(call(api_request(invalid), "plugin-rejected"), Value::Null);
                    for operation in ["summary", "unread", "group-overview", "unread-by-key"] {
                        if api_operation == Some(operation) {
                            continue;
                        }
                        let input = if operation == "unread-by-key" {
                            json!({"key":format!("group:{API_GROUP}")})
                        } else {
                            json!({"group":API_GROUP})
                        };
                        let mut other = selection_for(input);
                        other["scope"] =
                            json!(format!("api:dev.ekdys.chat-ts/conversation/1/{operation}"));
                        assert_eq!(call(api_request(other), "plugin-rejected"), Value::Null);
                    }
                    let mut forged = selection();
                    forged["input"]["subject"] = credentials["id"].clone();
                    assert_eq!(call(api_request(forged), "plugin-rejected"), Value::Null);
                    assert_eq!(
                        call(
                            json!({"operation":api_operation.unwrap(),"group":API_GROUP}),
                            "plugin-rejected"
                        ),
                        Value::Null
                    );
                    if conversation_count {
                        assert_eq!(call(direct_count(), "plugin-rejected"), Value::Null);
                    }
                }
            }
            1 => {
                assert_eq!(
                    call(list(), "plugin-read"),
                    json!({"entries":[{"peer":peer,"status":"incoming","invitation":1}],
                        "nextAfter":null,"accountNames":account_names(peer)})
                );
                call(
                    json!({"operation":"friend_accept","peer":peer,"invitation":1}),
                    "plugin-committed",
                );
                if plugin_api {
                    assert_eq!(
                        call(api_request(selection()), "plugin-rejected"),
                        Value::Null
                    );
                }
            }
            2 => {
                if plugin_api {
                    local.write_all(b"stop extension\n").unwrap();
                    assert_eq!(read(&mut child, &mut offset), "control_ok");
                    assert_eq!(
                        call(api_request(selection()), "plugin-rejected"),
                        Value::Null
                    );
                    local.write_all(b"start extension\n").unwrap();
                    assert_eq!(read(&mut child, &mut offset), "control_ok");
                    assert_eq!(call(api_request(selection()), "plugin-read"), projection);
                    local.write_all(b"stop app\n").unwrap();
                    assert_eq!(read(&mut child, &mut offset), "control_ok");
                    assert_eq!(
                        call(api_request(selection()), "plugin-rejected"),
                        Value::Null
                    );
                    local.write_all(b"start app\n").unwrap();
                    assert_eq!(read(&mut child, &mut offset), "control_ok");
                    assert_eq!(
                        call(api_request(selection()), "plugin-rejected"),
                        Value::Null
                    );
                    local.write_all(b"start extension\n").unwrap();
                    assert_eq!(read(&mut child, &mut offset), "control_ok");
                    assert_eq!(call(api_request(selection()), "plugin-read"), projection);
                }
                assert_eq!(
                    call(json!({"operation":"open","peer":peer}), "plugin-committed"),
                    json!({"messages":[],"nextBefore":null,"nextAfter":null,
                        "latestSequence":null,"readThrough":0,"unreadCount":0,
                        "formatMask":191,"maxBytes":1_073_741_824,"maxCount":4})
                );
                let receipt = call(
                    json!({"operation":"send","peer":peer,"token":"a".repeat(32),"text":message}),
                    "plugin-committed",
                );
                let sent_at = receipt["sentAt"].as_u64().filter(|time| *time > 0).unwrap();
                assert_eq!(
                    receipt,
                    json!({"status":"sent","sequence":1,"sentAt":sent_at,
                        "accountNames":account_names(users[step % 2])})
                );
                committed_time = Some(sent_at);
                if conversation_count {
                    assert_eq!(call(direct_count(), "plugin-read"), json!({"count":"0"}));
                }
            }
            3 => {
                let search =
                    || json!({"operation":"search","peer":peer,"query":"process","before":null});
                let window =
                    || json!({"operation":"conversation_window","peer":peer,"before":null});
                let entry =
                    json!({"sequence":1,"sender":peer,"text":message,"sentAt":committed_time});
                let view = json!({"messages":[entry],"accountNames":account_names(peer),
                    "nextBefore":null,"nextAfter":null,"latestSequence":1,"readThrough":0,"unreadCount":1,
                    "formatMask":191,"maxBytes":1_073_741_824,"maxCount":4});
                if conversation_count {
                    assert_eq!(call(direct_count(), "plugin-read"), json!({"count":"1"}));
                }
                assert_eq!(
                    call(json!({"operation":"open","peer":peer}), "plugin-read"),
                    view
                );
                assert_eq!(
                    call(search(), "plugin-read"),
                    json!({"messages":[{"sequence":1,"sender":peer,"text":message}],
                        "nextBefore":null,"accountNames":account_names(peer)})
                );
                assert_eq!(
                    call(
                        json!({"operation":"mark_read","peer":peer,"through":1}),
                        "plugin-committed"
                    )["unreadCount"],
                    0
                );
                let refreshed = call(window(), "plugin-read");
                assert_eq!(refreshed["readThrough"], 1);
                assert_eq!(refreshed["unreadCount"], 0);
                if conversation_count {
                    assert_eq!(call(direct_count(), "plugin-read"), json!({"count":"0"}));
                    call(json!({"operation":"leave","peer":peer}), "plugin-committed");
                    assert_eq!(call(direct_count(), "plugin-rejected"), Value::Null);
                }
                local.write_all(b"stop app\n").unwrap();
                assert_eq!(read(&mut child, &mut offset), "control_ok");
                call(window(), "plugin-rejected");
            }
            _ => unreachable!(),
        }
        let check = || {
            json!({"operation":"plugincheck","plugin":package.manifest().name,
                              "lease":opened["lease"],"widgetId":1})
        };
        let active = request(check(), "plugin-current");
        let traffic = &active["pluginTraffic"];
        assert!(traffic["uploaded"].as_u64().unwrap() > 0);
        assert!(traffic["downloaded"].as_u64().unwrap() > 0);
        assert!(traffic["elapsedMicros"].as_u64().unwrap() > 0);
        let current = request(check(), "plugin-current");
        assert_eq!(current["pluginTraffic"]["uploaded"], traffic["uploaded"]);
        assert_eq!(
            current["pluginTraffic"]["downloaded"],
            traffic["downloaded"]
        );
        assert!(
            current["pluginTraffic"]["elapsedMicros"].as_u64().unwrap()
                >= traffic["elapsedMicros"].as_u64().unwrap()
        );
        let mut stale = check();
        stale["widgetId"] = 2.into();
        let denied = request(stale, "plugin-denied");
        assert!(denied.get("pluginTraffic").is_none());
        request(json!({"operation":"logout"}), "logged-out");
        client::end(process, true);
    }

    // A native build can also exercise the installed GUI catalog and the exact
    // anonymous native-account transport, including a message sent by a second process.
    if let Some(probe) = gui_probe {
        local.write_all(b"start app\n").unwrap();
        assert_eq!(read(&mut child, &mut offset), "control_ok");
        let profile = json!({"id":"account","origin":format!("https://peer.ekdys.test:{}",address.port()),
            "address":address.ip().to_string(), "certificate":pki.pin(1),"crl_sha256":pki::hash(&pki.crls),
            "roots":std::str::from_utf8(&pki.root).unwrap(),"crls":std::str::from_utf8(&pki.crls).unwrap(),
            "account_authority":instance,"account_deployment":"a".repeat(64)}).to_string();
        let checked = client::check_public_profile(&cli, &profile);
        let library = config.join("installed");
        install_client_plugin(&cli, &library, &client_package, &digest);
        let other_digest = install_other_chat_package(&cli, &config, &library, &client_package);
        let open_workspace = |mode: &str, credentials: &Value, peer: Option<&Value>| {
            let mut input = json!({"profile":profile,"connectionSha256":checked["connectionSha256"],
                "user":credentials["id"],"password":credentials["password"],"library":library,"pluginDigest":digest});
            if let Some(peer) = peer {
                input["peer"] = peer["id"].clone();
                input["peerPassword"] = peer["password"].clone();
                input["otherDigest"] = other_digest.clone().into();
            }
            probe_workspace(Path::new(&probe), &cli, mode, input)
        };
        for (mode, credentials) in [("chat-sender", &alice), ("chat-receiver", &bob)] {
            open_workspace(mode, credentials, None);
        }
        // Both group participants use one account session each, exercising the
        // workflow within the same deployment's unchanged login budget.
        open_workspace("group-management", &alice, Some(&bob));
    }

    local.write_all(b"quit\n").unwrap();
    let (output, timed_out) = child.finish(Duration::from_secs(8)).unwrap();
    assert!(
        !timed_out && output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains(message));
    let text = std::str::from_utf8(&output.stdout).unwrap();
    let receipt: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(receipt["state"], "current-files");
    if let Some(address) = registration_address {
        let account: Value = serde_json::from_str(text.lines().rev().nth(1).unwrap()).unwrap();
        assert_eq!(account["state"], "account-directory");
        assert_eq!(account["instance"], instance);
        assert_eq!(account["recordHash"], bob["recordHash"]);
        assert_eq!(account["revision"], bob["revision"]);
        assert!(std::net::TcpStream::connect(address).is_err());
    }
    assert!(std::net::TcpStream::connect(address).is_err());
}

pub(in super::super) fn probe_workspace(
    probe: &Path,
    cli: &Path,
    mode: &str,
    fields: Value,
) -> Option<String> {
    let mut command = Command::new(probe);
    command.arg(cli).arg(mode).stdin(Stdio::piped());
    let mut native = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let mut input = native.take_stdin().unwrap();
    serde_json::to_writer(&mut input, &fields).unwrap();
    drop(input);
    let (result, timed_out) = native.finish(Duration::from_secs(18)).unwrap();
    let failure = std::str::from_utf8(&result.stderr)
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("workspace action failed: "))
        })
        .filter(|action| {
            action.len() <= 32
                && action
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
        })
        .unwrap_or("probe");
    let code = std::str::from_utf8(&result.stderr)
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("workspace rejected code: "))
        })
        .filter(|code| {
            !code.is_empty()
                && code.len() <= 60
                && code
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
        })
        .unwrap_or("workspace_failed");
    assert!(
        !timed_out && result.status.success(),
        "{mode} failed at {failure}: {code}"
    );
    let reply = std::str::from_utf8(&result.stdout).unwrap().trim();
    if mode == "group-create" {
        assert!(ekdys_core::encoding::parse_hex::<16>(reply).is_some());
        return Some(reply.into());
    }
    assert_eq!(
        reply,
        match mode {
            "chat-overlap" => "native-chat-received\nnative-chat-sent",
            "chat-sender" => "native-chat-sent",
            "chat-receiver" => "native-chat-received",
            op => op,
        }
    );
    None
}

pub(in super::super) fn install_other_chat_package(
    cli: &Path,
    directory: &Path,
    library: &Path,
    package: &Path,
) -> String {
    let other = directory.join("other-client");
    fs::DirBuilder::new().mode(0o700).create(&other).unwrap();
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(package.join("plugin.json")).unwrap()).unwrap();
    manifest["name"] = "dev.ekdys.chat-unselected".into();
    fs::write(other.join("plugin.json"), manifest.to_string()).unwrap();
    fs::copy(package.join("plugin.js"), other.join("plugin.js")).unwrap();
    let selected = ekdys_package::Package::read(package).unwrap();
    for part in ekdys_package::ResourceLayout::for_manifest(selected.manifest())
        .unwrap()
        .packs()
    {
        fs::copy(package.join(&part.name), other.join(part.name)).unwrap();
    }
    let selected = ekdys_package::Package::read(&other).unwrap();
    let digest = hex(selected.sha256());
    install_client_plugin(cli, library, &other, &digest);
    digest
}

pub(in super::super) fn install_client_plugin(
    cli: &Path,
    library: &Path,
    package: &Path,
    digest: &str,
) {
    let mut gui = crate::supervision::launch(|| {
        Command::new(cli)
            .arg("gui")
            .arg(library)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
    })
    .unwrap();
    let mut output = gui.stdout.take().unwrap();
    let mut input = gui.stdin.take().unwrap();
    let mut read = || {
        let mut header = [0; 4];
        output.read_exact(&mut header).unwrap();
        let bytes = u32::from_be_bytes(header) as usize;
        assert!((1..=32768).contains(&bytes));
        let mut value = vec![0; bytes];
        output.read_exact(&mut value).unwrap();
        serde_json::from_slice::<Value>(&value).unwrap()
    };
    let session = read()["session"].clone();
    assert!(session.is_string());
    for (index, (mut request, expected)) in [
        (
            json!({"operation":"plugin_select_local","path":package,"archive":false}),
            "plugin_selection",
        ),
        (
            json!({"operation":"plugin_install_selection","selection":1,"sha256":digest}),
            "plugin_changed",
        ),
        (json!({"operation":"shutdown"}), "closed"),
    ]
    .into_iter()
    .enumerate()
    {
        request["sequence"] = (index + 1).into();
        request["session"] = session.clone();
        let bytes = serde_json::to_vec(&request).unwrap();
        input
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .unwrap();
        input.write_all(&bytes).unwrap();
        assert_eq!(read()["status"], expected);
    }
    drop(input);
    assert!(gui.wait().unwrap().success());
}
