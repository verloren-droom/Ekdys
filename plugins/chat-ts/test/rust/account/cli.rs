//! Run the trusted CLI against the real account service and chat worker.
use super::*;

#[allow(dead_code)] // This journey only needs command capture and exit supervision.
#[path = "../../../../../apps/ekdys-server/tests/startup/supervision.rs"]
mod supervision;
use supervision::{ChildOwner, OutputMode};

#[path = "../../../../../apps/ekdys-server/tests/support/account_cli.rs"]
mod account_cli;
use account_cli::{change, cli_start, end, receive, receive_bound, send, send_bound, start_local};
use std::{
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    process::{Command, Stdio},
};

#[test]
#[ignore = "requires same-source CLI, chat package and actual worker"]
fn actual_cli_carries_private_chat_requests() {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit test CLI"));
    assert!(cli.is_absolute() && cli.is_file());
    with_chat_application(|fixture| {
        let registry = Directory::new();
        let record = registry.0.join("servers.enc");
        let expected = chat_registry(&cli, &record, fixture);
        let pki = fixture.pki;
        let package = fixture.bundle;
        let digest = encode_hex(&fixture.package);
        let users = fixture.users;
        let passwords = fixture.passwords;
        let authority = fixture.owner.authority_instance().unwrap();
        let transport = transport(pki);
        let names = fixture
            .selected
            .each_ref()
            .map(|identity| format!("User-{}", encode_hex(&identity.user[..4])));
        let mut last_lease = None::<String>;

        for step in 0..4 {
            let side = step % 2;
            let user = users[side];
            let password = passwords[side];
            let (child, mut channel) = cli_start(&cli, &record, "connect-account", Some(&expected));
            let previous = last_lease.as_deref();
            let digest = digest.as_str();
            let authority = authority.as_str();
            let sender_name = &names[0];
            let peer_name = &names[1 - side];
            last_lease = Some(std::thread::scope(|threads| {
                let client = threads.spawn(move || {
                    send(
                        &mut channel,
                        &json!({"operation":"password", "authority":authority, "deployment":DEPLOYMENT,
                               "user":user, "password":password}),
                    );
                    let identity = receive(&mut channel, 2).unwrap();
                    assert_eq!(identity["state"], "logged-in");
                    assert_eq!(identity["id"], user);
                    assert_eq!(identity["role"], "user");
                    let mut sequence = 0;
                    let mut request = |mut fields: Value| {
                        sequence += 1;
                        fields["sequence"] = sequence.into();
                        send(&mut channel, &fields);
                        let reply = receive(&mut channel, 2).unwrap();
                        assert_eq!(reply["sequence"], sequence);
                        assert_eq!(reply["id"], user);
                        reply
                    };
                    let opened = request(json!({
                        "operation":"pluginopen", "package":package, "sha256":digest,
                        "widgetId":1, "background":false,
                    }));
                    assert_eq!(opened["state"], "plugin-open");
                    let lease = opened["lease"].as_str().unwrap();
                    let call = |lease: &str, value: Value| {
                        json!({"operation":"plugincall", "plugin":CHAT, "widgetId":1,
                               "lease":lease, "value":value.to_string()})
                    };
                    let list = || json!({"operation":"friend_list","after":null});
                    if let Some(previous) = previous {
                        let rejected = request(call(previous, list()));
                        assert_eq!(rejected["state"], "plugin-denied");
                        assert!(rejected.get("value").is_none());
                    }
                    let mut chat_call = |payload| {
                        let reply = request(call(lease, payload));
                        let body = || {
                            secret(reply["value"].as_str().expect("chat projection"))
                        };
                        Ok(match reply["state"].as_str() {
                            Some("plugin-read") => plugins::CallReply::Read(body()),
                            Some("plugin-committed") => plugins::CallReply::Committed(body()),
                            Some("plugin-rejected") => plugins::CallReply::Rejected,
                            _ => return Err("unexpected CLI chat reply"),
                        })
                    };
                    let lookup = || json!({"operation":"group_lookup","group":GROUP});
                    if step == 1 {
                        assert_eq!(
                            value(chat_call(lookup()).unwrap(), false),
                            json!({"status":"available","name":"Test group"})
                        );
                    }
                    exercise_chat(step, users[1 - side], sender_name, &mut chat_call).unwrap();
                    let expected = match step {
                        1 => Some(json!({"status":"requested","name":"Test group","invitation":1})),
                        3 => Some(json!({"status":"member","name":"Test group","role":"member"})),
                        _ => None,
                    };
                    if let Some(expected) = expected {
                        assert_eq!(value(chat_call(lookup()).unwrap(), false), expected);
                    }
                    let invited_group = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
                    if step == 2 {
                        let peer = users[1 - side];
                        let candidates =
                            json!({"operation":"friend_list","after":null,"status":"friend"});
                        assert_eq!(
                            value(chat_call(candidates).unwrap(), false),
                            json!({"entries":[{"peer":peer,"status":"friend","friendship":1}],"nextAfter":null,
                                   "accountNames":{(peer):peer_name}})
                        );
                        let create = json!({
                            "operation":"group_create", "group":invited_group,
                            "name":"Project", "invitees":[peer]
                        });
                        assert_eq!(
                            value(chat_call(create).unwrap(), true)["invites"],
                            json!([{"peer":peer,"invitation":1}])
                        );
                    }
                    if step == 3 {
                        let receipt = chat_call(json!({
                            "operation":"group_lookup","group":invited_group,
                        })).unwrap();
                        assert_eq!(
                            value(receipt, false),
                            json!({"status":"invited","name":"Project","invitation":1})
                        );
                        let join = json!({
                            "operation":"group_accept","group":invited_group,"invitation":1,
                        });
                        assert_eq!(value(chat_call(join).unwrap(), true)["role"], "member");
                        let sender = users[1 - side];
                        let search = request(call(lease, json!({
                            "operation":"search", "peer":sender, "sender":sender,
                            "query":"ＳＹＮＴＨＥＴＩＣ", "before":null,
                        })));
                        assert_eq!(search["state"], "plugin-read");
                        assert_eq!(
                            ekdys_core::parse_json(search["value"].as_str().unwrap()).unwrap(),
                            json!({"messages":[{"sequence":1,"sender":sender,"text":TEXT}],"nextBefore":null,
                                   "accountNames":{(sender):sender_name}})
                        );
                    }
                    assert_eq!(
                        request(json!({"operation":"pluginclose", "plugin":CHAT, "widgetId":1, "lease":lease}))["state"],
                        "plugin-closed"
                    );
                    assert_eq!(request(call(lease, list()))["state"], "plugin-denied");
                    assert_eq!(request(json!({"operation":"logout"}))["state"], "logged-out");
                    end(child, true);
                    lease.to_owned()
                });
                fixture.serve(transport.clone()).unwrap();
                client.join().unwrap()
            }));
        }
    });
}

fn chat_registry(cli: &Path, record: &Path, fixture: &ChatFixture<'_>) -> String {
    let address = fixture.listener.local_addr().unwrap();
    let pki = fixture.pki;
    let initial = change(cli, record, None, None);
    let configured = change(
        cli,
        record,
        Some(&initial),
        Some(json!({
            "operation":"add", "id":"chat", "origin":format!("https://peer.ekdys.test:{}", address.port()),
            "address":"127.0.0.1", "certificate":pki.pin(1), "crl_sha256":peer_pki::hash(&pki.crls),
            "roots":std::str::from_utf8(&pki.root).unwrap(), "crls":std::str::from_utf8(&pki.crls).unwrap(),
        })),
    );
    change(
        cli,
        record,
        Some(&configured),
        Some(json!({"operation":"default","server":"chat"})),
    )
}

fn inspect_account_profile(cli: &Path, profile: &str) -> String {
    let mut child = Command::new(cli)
        .arg("gui")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = child.stdout.take().unwrap();
    let mut reply = || {
        let mut length = [0; 4];
        output.read_exact(&mut length).unwrap();
        let length = u32::from_be_bytes(length) as usize;
        assert!((1..=16384).contains(&length));
        let mut bytes = vec![0; length];
        output.read_exact(&mut bytes).unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let hello = reply();
    let request = serde_json::to_vec(&json!({
        "operation":"server_profile", "sequence":1, "session":hello["session"], "bytes":profile.len(),
    })).unwrap();
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(&(request.len() as u32).to_be_bytes())
        .unwrap();
    input.write_all(&request).unwrap();
    input.write_all(profile.as_bytes()).unwrap();
    let reply = reply();
    drop(input);
    assert!(child.wait().unwrap().success());
    reply["connectionSha256"].as_str().unwrap().into()
}

#[test]
#[ignore = "requires same-source CLI, chat package and actual worker"]
fn actual_cli_workspace_reads_chat_under_current_grant() {
    exercise_workspace(false);
}

#[test]
#[ignore = "requires same-source CLI, chat package and actual worker"]
fn actual_cli_workspace_transfers_attachment_pages() {
    exercise_workspace(true);
}

fn exercise_workspace(paged: bool) {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit test CLI"));
    assert!(cli.is_absolute() && cli.is_file());
    with_chat_application_limits(
        Limits::new(128, 1024 * 1024).unwrap(),
        8192,
        Duration::from_secs(180),
        |fixture| {
            let library = Directory::new();
            let packages = library.0.join("packages");
            DirBuilder::new().mode(0o700).create(&packages).unwrap();
            let pki = fixture.pki;
            let address = fixture.listener.local_addr().unwrap();
            let transport = transport(pki);
            let tls = PasswordClient::new(
                &pki.pin(1),
                &pki.root,
                Revocations::new(&peer_pki::hash(&pki.crls), &pki.crls).unwrap(),
                true,
            )
            .unwrap();
            let users = fixture.users;
            let passwords = fixture.passwords;
            let package_sha256 = fixture.package;
            for step in 0..3 {
                let side = step % 2;
                let peer = users[1 - side];
                let selection = fixture.selected[side].clone();
                std::thread::scope(|threads| {
                    let write = threads.spawn(|| {
                    let lifetime = live::Lifetime::new(Instant::now());
                    let network = Control::for_live(&lifetime, &|| false);
                    tls.converse(address, "peer.ekdys.test", &network, |wire| {
                        password::login_public(wire, &selection,
                            password::Credential::Password(secret(passwords[side])), |session| {
                                let lease = session.open_plugin(&package_sha256, false)?.lease().unwrap();
                                let mut call = |request: Value| {
                                    session.call_plugin(&package_sha256, &lease, &request.to_string())
                                };
                                match step {
                                    0 => {
                                        value(call(json!({"operation":"friend_request","peer":peer}))?, true);
                                    }
                                    1 => {
                                        value(call(json!({"operation":"friend_accept","peer":peer,"invitation":1}))?, true);
                                    }
                                    _ => {
                                        value(call(json!({"operation":"open","peer":peer}))?, true);
                                        value(call(json!({"operation":"send","peer":peer,"token":"1".repeat(32),"text":TEXT}))?, true);
                                    }
                                }
                                session.logout()
                            },
                        )
                    })
                });
                    fixture.serve(transport.clone()).unwrap();
                    write.join().unwrap().unwrap();
                });
            }
            let authority = fixture.owner.authority_instance().unwrap();
            let package = fixture.bundle;
            let digest = encode_hex(&package_sha256);
            let profile = json!({
            "id":"chat", "origin":format!("https://peer.ekdys.test:{}", address.port()),
            "address":"127.0.0.1", "certificate":pki.pin(1), "crl_sha256":peer_pki::hash(&pki.crls),
            "roots":std::str::from_utf8(&pki.root).unwrap(), "crls":std::str::from_utf8(&pki.crls).unwrap(),
            "account_authority":authority,"account_deployment":DEPLOYMENT,
        }).to_string();
            let expected = inspect_account_profile(&cli, &profile);
            let installed = packages.join(&digest);
            ekdys_package::Package::read(package)
                .unwrap()
                .publish_new(
                    &installed,
                    &ekdys_package::source::Origin::Local,
                    &digest,
                    &|| Ok(()),
                )
                .unwrap();
            let catalog = library.0.join("catalog.json");
            fs::write(
                &catalog,
                json!({"version":1,"packages":[digest]}).to_string(),
            )
            .unwrap();
            fs::set_permissions(&catalog, fs::Permissions::from_mode(0o600)).unwrap();
            let mut command = Command::new(&cli);
            command.args(["server", "connect-public-account", &expected]);
            let (child, mut channel) = start_local(command);
            let binding = ekdys_core::encoding::parse_hex(&expected).unwrap();
            std::thread::scope(|threads| {
                let client = threads.spawn(move || {
                let send = |channel: &mut std::os::unix::net::UnixStream, value: &Value| {
                    send_bound(
                        channel,
                        &mut Zeroizing::new(serde_json::to_vec(value).unwrap()),
                        &binding,
                    );
                };
                let receive = |channel: &mut std::os::unix::net::UnixStream| {
                    serde_json::from_slice::<Value>(&receive_bound(channel, 2, &binding).unwrap())
                        .unwrap()
                };
                send(
                    &mut channel,
                    &json!({"profile":profile,"connectionSha256":expected,
                    "user":users[1],"password":passwords[1],"library":library.0}),
                );
                assert_eq!(receive(&mut channel)["state"], "logged-in");
                let mut sequence = 0;
                let mut request = |mut fields: Value| {
                    sequence += 1;
                    fields["sequence"] = sequence.into();
                    send(&mut channel, &fields);
                    let reply = receive(&mut channel);
                    assert_eq!(reply["sequence"], sequence);
                    assert_eq!(reply["id"], users[1]);
                    reply
                };
                let open = |digest: &str| {
                    json!({
                        "operation":"workspace",
                        "request":{"operation":"open","sha256":digest},
                    })
                };
                assert_eq!(
                    request(open(&"0".repeat(64)))["workspace"]["status"],
                    "rejected"
                );
                let direct_path = request(json!({"operation":"workspace",
                    "request":{"operation":"open","package":package,"sha256":digest}}));
                assert_eq!(direct_path["workspace"]["status"], "rejected");
                let consent = request(open(&digest))["workspace"].clone();
                assert_eq!(consent["status"], "consent");
                let lock = fs::File::open(installed).unwrap();
                assert!(lock.try_lock().is_err());
                let denied = consent["widgetId"].as_u64().unwrap();
                let mount = |widget, selected: &[&str]| {
                    json!({
                        "operation":"workspace",
                        "request":{"operation":"consent","widgetId":widget,"selected":selected},
                    })
                };
                let rejected =
                    request(mount(denied, &["client.notification.show"]))["workspace"].clone();
                assert_eq!(rejected["status"], "rejected");
                assert_eq!(rejected["code"], "gui_required_permission_missing");
                let widget = request(open(&digest))["workspace"]["widgetId"]
                    .as_u64()
                    .unwrap();
                let selected = ["client.account.invoke", "client.background.run"];
                let view = request(mount(widget, &selected))["workspace"].clone();
                assert_eq!(view["status"], "view");
                assert_eq!(view["pluginConnection"]["background"], false);
                let hidden = request(json!({"operation":"workspace","request":{
                    "operation":"action", "widgetId":widget,"revision":1,
                    "action":view["view"]["syncAction"],"background":true,
                }}));
                assert_eq!(hidden["workspace"]["code"], "gui_background_denied");
                assert!(view["pluginConnection"]["traffic"]["uploaded"].as_u64().unwrap() > 0);
                assert!(view["pluginConnection"]["traffic"]["downloaded"].as_u64().unwrap() > 0);
                let entries = view["view"]["navigation"]["items"].as_array().unwrap();
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0]["unreadCount"], 1);
                assert_eq!(view["view"]["badge"]["count"], 1);
                let peer = entries[0]["id"].as_str().unwrap();
                let select = |widget, revision| {
                    json!({
                        "operation":"workspace",
                        "request":{"operation":"action","widgetId":widget,"revision":revision,
                                   "action":"conversation","value":peer},
                    })
                };
                assert_eq!(
                    request(select(denied, 1))["workspace"]["status"],
                    "rejected"
                );
                let conversation = request(select(widget, 1))["workspace"].clone();
                assert_eq!(
                    conversation["status"], "view",
                    "workspace rejected with static code {}",
                    conversation["code"]
                );
                assert_eq!(conversation["view"]["navigation"]["selected"], peer);
                assert_eq!(conversation["view"]["items"][0]["text"], TEXT);
                assert_eq!(conversation["view"]["items"][0]["side"], "incoming");
                assert_eq!(
                    request(select(widget, 1))["workspace"]["status"],
                    "rejected"
                );
                let send_reply = || json!({"operation":"workspace","request":{
                    "operation":"action","widgetId":widget,"revision":2,
                    "action":"send-message","value":"Synthetic reply",
                    "quote":{"id":"m1","range":{"start":0,"end":9}},
                }});
                let sent = request(send_reply())["workspace"].clone();
                assert_eq!(sent["status"], "view", "send failed with {}", sent["code"]);
                assert_eq!(sent["view"]["items"][1]["text"], "Synthetic reply");
                assert_eq!(sent["view"]["items"][1]["side"], "outgoing");
                assert_eq!(sent["view"]["items"][1]["quote"]["text"], "Synthetic");
                assert_eq!(request(send_reply())["workspace"]["status"], "rejected");
                let mut updated = request(json!({"operation":"workspace","request":{
                    "operation":"action","widgetId":widget,"revision":3,"action":sent["view"]["syncAction"],
                }}))["workspace"].clone();
                assert_eq!(updated["status"], "view", "sync failed with {}", updated["code"]);
                assert_eq!(updated["view"]["items"][1]["text"], "Synthetic reply");
                assert_eq!(updated["view"]["items"][1]["quote"]["text"], "Synthetic");
                assert_eq!(updated["pluginConnection"]["background"], false);
                if !paged {
                    // Keep synchronizing beyond the former session command budget,
                    // then continue with foreground release and actual user actions.
                    for _ in 0..130 {
                        updated = request(json!({"operation":"workspace","request":{
                            "operation":"action","widgetId":widget,"revision":updated["revision"],
                            "action":updated["view"]["syncAction"],
                        }}))["workspace"].clone();
                        assert_eq!(updated["status"], "view", "sync failed with {}", updated["code"]);
                    }
                }
                let released = request(json!({"operation":"workspace",
                    "request":{"operation":"release_foreground"}}));
                assert_eq!(released["workspace"], json!({
                    "status":"foreground_released","sequence":released["sequence"],
                }));
                assert!(lock.try_lock().is_err());
                let mut act = |revision: &Value, action: &str, value: Option<&str>| {
                    let mut command = json!({"operation":"action","widgetId":widget,
                        "revision":revision,"action":action});
                    if let Some(value) = value {
                        command["value"] = value.into();
                    }
                    request(json!({"operation":"workspace", "request":command}))["workspace"].clone()
                };
                assert_eq!(conversation["view"]["navigation"]["items"][0]["unreadCount"], 0);
                assert!(conversation["view"].get("badge").is_none());
                let menu = act(&updated["revision"], "conversation-options", None);
                assert_eq!(menu["status"], "view");
                assert_eq!(menu["widgetId"], widget);
                assert!(menu.get("pluginConnection").is_none());
                let search = act(&menu["revision"], "search-history", None);
                assert_eq!(search["view"]["input"]["id"], "search-text");
                assert!(search.get("pluginConnection").is_none());
                let matches = act(&search["revision"], "search-text", Some("reply"));
                assert_eq!(matches["widgetId"], widget);
                assert_eq!(matches["pluginConnection"]["background"], false);
                assert_eq!(matches["view"]["navigation"]["items"][0]["id"], "m2");
                let found = act(&matches["revision"], "search-match", Some("m2"));
                assert_eq!(found["view"]["items"][1]["menuAction"]["id"], "retract");
                assert_eq!(found["view"]["items"][1]["quoteAction"], "locate-quote");
                let source = act(&found["revision"], "locate-quote", Some("m2"));
                assert_eq!(source["view"]["items"][0]["text"], TEXT);
                let withdrawn = act(&source["revision"], "retract", Some("m2"));
                assert_eq!(withdrawn["status"], "view");
                assert!(withdrawn["view"]["items"][1]["text"].is_null());
                let sync = withdrawn["view"]["syncAction"].as_str().unwrap();
                let projected = act(&withdrawn["revision"], sync, None);
                assert_eq!(projected["status"], "view");
                let confirmed = act(&projected["revision"], sync, None);
                assert_eq!(confirmed["view"]["items"][1]["id"], "m2");
                assert!(confirmed["view"]["items"][1]["text"].is_null());
                let image = include_bytes!("../../../resources/logo.png");
                let token = "ab".repeat(16);
                let image_digest = encode_hex(ring::digest::digest(&ring::digest::SHA256, image).as_ref());
                let mut revision = confirmed["revision"].clone();
                let mut send_image = |command: Value| {
                    let result = act(&revision, "send-attachment", Some(&command.to_string()));
                    assert_eq!(result["status"], if command[0] == "append" { "attachment_staged" } else { "view" }, "image action {} failed with {}", command[0], result["code"]);
                    assert!(result["view"].get("attachmentPart").is_none());
                    revision = result["revision"].clone();
                    result
                };
                send_image(json!(["start", token, 1]));
                for (part, bytes) in image.chunks(1152).enumerate() {
                    send_image(json!(["append", token, 0, part, image.len(), data_encoding::BASE64.encode(bytes), image_digest]));
                }
                let image_sent = send_image(json!(["send", token]));
                let message = image_sent["view"]["items"].as_array().unwrap().last().unwrap();
                assert_eq!(message["id"], "m3");
                assert_eq!(message["attachmentBytes"], image.len());
                assert_eq!(message["attachmentSha256"], image_digest);
                assert_eq!(act(&image_sent["revision"], "read-attachment", Some("m3:2"))["status"], "action_rejected");
                let mut loaded = Vec::new();
                for part in 0..image.len().div_ceil(1152) {
                    let view = act(&revision, "read-attachment", Some(&format!("m3:{part}")));
                    assert_eq!(view["status"], "attachment_part", "image read failed with {}", view["code"]);
                    let data = view["value"].as_str().unwrap();
                    loaded.extend(data_encoding::BASE64.decode(data.as_bytes()).unwrap());
                    revision = view["revision"].clone();
                }
                assert_eq!(loaded, image);
                let file = "Synthetic attachment from the chat fixture.\n".repeat(32);
                let token = "cd".repeat(16);
                let file_digest = encode_hex(ring::digest::digest(&ring::digest::SHA256, file.as_bytes()).as_ref());
                let mut send_file = |command: Value| {
                    let result = act(&revision, "send-attachment", Some(&command.to_string()));
                    assert_eq!(result["status"], if matches!(command[0].as_str(), Some("append" | "write-part" | "write-page")) { "attachment_staged" } else { "view" }, "file action {} (part {}) failed with {}", command[0], command[3], result["code"]);
                    revision = result["revision"].clone();
                    result
                };
                let names = ["brief.txt", "checklist.txt"];
                send_file(json!(["start", token, names.len()]));
                for (index, name) in names.into_iter().enumerate() {
                    for (part, bytes) in file.as_bytes().chunks(1152).enumerate() {
                        send_file(json!(["append", token, index, part, file.len(), data_encoding::BASE64.encode(bytes), file_digest, name]));
                    }
                }
                let file_sent = send_file(json!(["send", token]));
                let items = file_sent["view"]["items"].as_array().unwrap();
                assert_eq!(items[items.len() - 2]["attachmentName"], "brief.txt");
                assert_eq!(items[items.len() - 1]["attachmentName"], "checklist.txt");
                let clip = large_playback_fixture();
                let clip_digest = encode_hex(ring::digest::digest(&ring::digest::SHA256, &clip).as_ref());
                let token = "de".repeat(16);
                let upload = Instant::now();
                send_file(json!(["start", token, 1]));
                assert_eq!(file_sent["view"]["attachments"]["pageTransfer"], true);
                let (prepare, write, parts) = if paged {
                    ("prepare-pages", "write-page", 8)
                } else {
                    ("prepare", "write-part", 1)
                };
                send_file(json!([prepare, token, [{
                    "bytes":clip.len(),"sha256":clip_digest,"name":"playback.mp4",
                }]]));
                for (page, bytes) in clip.chunks(1152 * parts).enumerate() {
                    send_file(json!([write, token, 0, page * parts, data_encoding::BASE64.encode(bytes)]));
                }
                let media_sent = send_file(json!(["send", token]));
                eprintln!("512 KiB attachment upload: {:?}", upload.elapsed());
                assert!(upload.elapsed() < Duration::from_secs(120));
                let messages = media_sent["view"]["items"].as_array().unwrap();
                let media = messages.last().unwrap();
                assert_eq!(media["id"], "m6");
                assert_eq!(media["attachmentName"], "playback.mp4");
                assert_eq!(media["attachmentSha256"], clip_digest);
                let revision = &media_sent["revision"];
                if paged {
                    let mut received = Vec::new();
                    for part in (0..clip.len().div_ceil(1152)).step_by(8) {
                        let page = act(revision, "read-attachment", Some(&format!("m6:{part}:page")));
                        assert_eq!(page["status"], "attachment_part", "page {part}: {}", page["code"]);
                        received.extend(data_encoding::BASE64.decode(page["value"].as_str().unwrap().as_bytes()).unwrap());
                    }
                    assert_eq!(received.len(), clip.len());
                    assert_eq!(received, clip);
                }
                assert_eq!(
                    act(revision, "read-attachment", Some("m6:999"))["status"],
                    "action_rejected"
                );
                let still_active = act(revision, "send-message", Some("Sent after the large attachment"));
                assert_eq!(still_active["status"], "view", "{}", still_active["code"]);
                assert_eq!(still_active["widgetId"], widget);
                assert_eq!(still_active["view"]["items"].as_array().unwrap().last().unwrap()["text"],
                    "Sent after the large attachment");
                let detached = request(json!({"operation":"workspace",
                    "request":{"operation":"separate","widgetId":widget}}));
                assert_eq!(detached["workspace"]["status"], "separated");
                let direct = request(json!({"operation":"pluginopen","package":package,
                    "sha256":digest,"widgetId":1,"background":false}));
                assert_eq!(direct["state"], "plugin-mode-conflict");
                let review = request(json!({"operation":"workspace","request":{
                    "operation":"open","sha256":digest,"review":true}}));
                assert_eq!(review["workspace"]["granted"], json!(selected));
                let candidate = review["workspace"]["widgetId"].as_u64().unwrap();
                assert_ne!(candidate, widget);
                let close = request(json!({"operation":"workspace",
                    "request":{"operation":"close","widgetId":candidate}}));
                assert_eq!(close["workspace"]["status"], "closed");
                lock.try_lock().unwrap();
                lock.unlock().unwrap();
                assert_eq!(
                    request(select(widget, 2))["workspace"]["status"],
                    "rejected"
                );
                assert_eq!(
                    request(json!({"operation":"logout"}))["state"],
                    "logged-out"
                );
                end(child, true);
            });
                fixture.serve(transport.clone()).unwrap();
                client.join().unwrap();
            });
            let configure = |engine: &mut crate::engine::Engine, command: Value, status: &str| {
                let closed = AtomicBool::new(false);
                let deadline = Instant::now() + Duration::from_secs(3);
                let control =
                    crate::engine::RequestControl::new(&closed, deadline, &closed, deadline);
                let result = engine
                    .manage_plugin(CHAT, None, None, command.to_string(), &control)
                    .unwrap();
                let receipt = serde_json::to_value(result).unwrap();
                assert_eq!(receipt["status"], status);
                ekdys_core::parse_json(receipt["value"].as_str().unwrap()).unwrap()
            };
            assert_eq!(
                configure(
                    fixture.engine,
                    json!({"operation":"set_formats","value":"pdf"}),
                    "committed"
                ),
                json!({"formats":"pdf"})
            );
            let ceiling = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(32));
            let current = ceiling.clone();
            fixture.engine.set_file_limit_reader(move || {
                Ok(crate::engine::FileTransferLimit::new(
                    Some(current.load(std::sync::atomic::Ordering::Acquire)),
                    None,
                ))
            });
            assert_eq!(
                configure(
                    fixture.engine,
                    json!({"operation":"set_max_count","value":"1"}),
                    "committed"
                ),
                json!({"maxCount":1})
            );
            assert_eq!(
                configure(
                    fixture.engine,
                    json!({"operation":"attachment_rules"}),
                    "read"
                ),
                json!({"formats":"pdf","maxCount":1})
            );
            let identity = fixture.selected[0].clone();
            let result = std::thread::scope(|threads| {
                let client = threads.spawn(|| {
                let lifetime = live::Lifetime::new(Instant::now());
                let network = Control::for_live(&lifetime, &|| false);
                tls.converse(address, "peer.ekdys.test", &network, |wire| {
                    password::login_public(
                        wire, &identity,
                        password::Credential::Password(secret(passwords[0])),
                        |session| {
                            let lease = session.open_plugin(&package_sha256, false)?.lease().unwrap();
                            let peer = users[1];
                            let mut call = |request: Value| {
                                session.call_plugin(&package_sha256, &lease, &request.to_string())
                            };
                            let window = value(call(json!({"operation":"conversation_window","peer":peer,"before":6}))?, false);
                            assert_eq!(window["formatMask"], 64);
                            assert_eq!(window["maxBytes"], 32);
                            assert_eq!(window["maxCount"], 1);
                            assert_eq!(value(call(json!({"operation":"attachment_slot","peer":peer,"count":2}))?, false),
                                json!({"status":"attachment_count_exceeded"}));
                            let token = "ef".repeat(16);
                            let oversized = [b' '; 33];
                            let rejected = value(call(json!({
                                "operation":"attachment_append","peer":peer,
                                "slot":5,"token":token,"count":1,"index":0,"part":0,"bytes":oversized.len(),
                                "data":data_encoding::BASE64.encode(&oversized),
                                "name":"paper.pdf","sha256":encode_hex(ring::digest::digest(&ring::digest::SHA256,&oversized).as_ref()),
                            }))?, false);
                            assert_eq!(rejected["status"], "attachment_too_large");
                            let blocked_read = value(call(json!({"operation":"attachment_read","peer":peer,"sequence":3,"slot":1,"part":1}))?, false);
                            assert_eq!(blocked_read, json!({"status":"attachment_too_large"}));
                            ceiling.store(1 << 30, std::sync::atomic::Ordering::Release);
                            let mut loaded = Vec::new();
                            for part in 0..2 {
                                let segment = value(call(json!({"operation":"attachment_read","peer":peer,"sequence":3,"slot":1,"part":part}))?, false);
                                loaded.extend(data_encoding::BASE64.decode(segment["data"].as_str().unwrap().as_bytes()).unwrap());
                            }
                            assert_eq!(loaded, include_bytes!("../../../resources/logo.png"));
                            assert_eq!(window["messages"][0]["attachment"]["name"], "brief.txt");
                            assert_eq!(window["messages"][1]["attachment"]["name"], "checklist.txt");
                            let expected = "Synthetic attachment from the chat fixture.\n".repeat(32);
                            for sequence in [4, 5] {
                                let mut loaded = Vec::new();
                                for part in 0..expected.len().div_ceil(1152) {
                                    let segment = value(call(json!({"operation":"attachment_read","peer":peer,"sequence":sequence,"slot":2,"part":part}))?, false);
                                    loaded.extend(data_encoding::BASE64.decode(segment["data"].as_str().unwrap().as_bytes()).unwrap());
                                }
                                assert_eq!(loaded, expected.as_bytes());
                            }
                            let clip = large_playback_fixture();
                            let page = json!({"operation":"attachment_read","peer":peer,"sequence":6,"slot":4,"part":0,"page":true});
                            assert!(matches!(call(page)?, plugins::CallReply::Rejected));
                            let mut received = Vec::new();
                            let download = Instant::now();
                            for part in (0..clip.len().div_ceil(1152)).step_by(if paged { 8 } else { 1 }) {
                                lifetime.step();
                                let mut request = json!({"operation":"attachment_read","peer":peer,"sequence":6,"slot":4,"part":part});
                                if paged {
                                    request["page"] = true.into();
                                }
                                let result = session.call_attachment(&package_sha256, &lease, &request.to_string())?;
                                assert!(matches!(result, plugins::CallReply::Read(_)), "attachment read rejected at part {part}");
                                let segment = value(result, false);
                                received.extend(data_encoding::BASE64.decode(segment["data"].as_str().unwrap().as_bytes()).unwrap());
                            }
                            eprintln!("512 KiB attachment download: {:?}", download.elapsed());
                            assert!(download.elapsed() < Duration::from_secs(120));
                            assert_eq!(received, clip);
                            assert_eq!(encode_hex(ring::digest::digest(&ring::digest::SHA256, &received).as_ref()),
                                encode_hex(ring::digest::digest(&ring::digest::SHA256, &clip).as_ref()));
                            let mut call = |request: Value| {
                                session.call_plugin(&package_sha256, &lease, &request.to_string())
                            };
                            let removed = value(call(json!({"operation":"leave","peer":peer}))?, true);
                            assert_eq!(removed["status"], "none");
                            assert!(matches!(
                                call(json!({"operation":"attachment_read","peer":peer,"sequence":3,"slot":1,"part":0}))?,
                                plugins::CallReply::Rejected
                            ));
                            session.logout()
                        },
                    )
                })
            });
                let served = fixture.serve(transport);
                client.join().unwrap().and(served)
            });
            result.unwrap();
        },
    );
}

fn large_playback_fixture() -> Vec<u8> {
    let mut clip = include_bytes!("../../../../../tests/fixtures/media/playback.mp4").to_vec();
    let size = 512 * 1024;
    let padding = u32::try_from(size - clip.len()).unwrap();
    clip.extend_from_slice(&padding.to_be_bytes());
    clip.extend_from_slice(b"free");
    clip.resize(size, 0);
    clip
}
