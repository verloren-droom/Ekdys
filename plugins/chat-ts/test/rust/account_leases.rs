//! Real GUI-account CLI substrate and server keep concurrent plugin leases isolated.
use super::super::*;

#[test]
#[ignore = "requires the matching CLI and built chat client package paths"]
fn actual_account_plugin_sessions_isolate_suspend_and_reopen() {
    let from_env = |key| {
        let path = PathBuf::from(std::env::var_os(key).expect("explicit test dependency"));
        assert!(path.is_absolute() && path.exists());
        path
    };
    let cli = from_env("EKDYS_TEST_CLI");
    let chat = from_env("EKDYS_TEST_CHAT_CLIENT");
    let peer = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/peer-ts");
    let chat_package = ekdys_package::Package::read(&chat).unwrap();
    let peer_package = ekdys_package::Package::read(&peer).unwrap();
    let chat_id = &chat_package.manifest().name;
    let peer_id = &peer_package.manifest().name;
    let chat_hash = hex(chat_package.sha256());
    let peer_hash = hex(peer_package.sha256());
    let mut policy = vec![2];
    policy.extend(chat_package.sha256());
    policy.push(0b11); // Background and display profile permission.
    policy.extend(ekdys_peer::account::plugins::open_payload(
        peer_package.sha256(),
        false,
    ));
    let pki = pki::Pki::new();
    let directory = Directory::new();
    let identity = fixture(&directory);
    let client = directory.0.join("client");
    fs::DirBuilder::new().mode(0o700).create(&client).unwrap();
    let registry = client.join("servers.enc");
    let mut hash = change(&cli, &registry, None, None);
    let mut old = None;

    for index in 0..4 {
        let first = index == 0;
        let (server, mut supervisor, ready) = server_with_policy(
            &directory,
            &identity,
            &pki,
            "--serve-user-session",
            Some(&policy),
        );
        let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
        hash = change(
            &cli,
            &registry,
            Some(&hash),
            Some(serde_json::json!({
                "operation": if first { "add" } else { "replace" }, "id": "chosen",
                "origin": format!("https://peer.ekdys.test:{}", address.port()),
                "address": "127.0.0.1", "certificate": pki.pin(1),
                "crl_sha256": pki::hash(&pki.crls),
                "roots": std::str::from_utf8(&pki.root).unwrap(),
                "crls": std::str::from_utf8(&pki.crls).unwrap(),
            })),
        );
        if first {
            hash = change(
                &cli,
                &registry,
                Some(&hash),
                Some(serde_json::json!({
                    "operation": "default", "server": "chosen",
                })),
            );
        }
        let (child, mut channel) = cli_start(&cli, &registry, "connect-account", Some(&hash));
        send(
            &mut channel,
            &serde_json::json!({
                "operation":"password", "authority":ready["instance"], "deployment":"a".repeat(64),
                "user":identity["id"], "password":identity["password"],
                "chain":std::str::from_utf8(pki.chain(0)).unwrap(),
                "key":std::str::from_utf8(&pki.key(0)).unwrap(),
            }),
        );
        assert_eq!(receive(&mut channel, 2).unwrap()["state"], "logged-in");
        let mut sequence = 0;
        let mut request = |mut request: serde_json::Value, expected: &str| {
            sequence += 1;
            request["sequence"] = sequence.into();
            send(&mut channel, &request);
            let reply = receive(&mut channel, 2).unwrap();
            assert_eq!(reply["sequence"], sequence);
            assert_eq!(reply["state"], expected);
            assert!(reply.get("token").is_none() && reply.get("remote").is_none());
            reply
        };
        let open = |package: &Path, sha256: &str, widget: u64, background: bool| {
            serde_json::json!({"operation":"pluginopen","package":package,"sha256":sha256,
                               "widgetId":widget,"background":background})
        };
        let use_session = |operation, plugin: &str, widget: u64, lease: &serde_json::Value| serde_json::json!({"operation":operation,"plugin":plugin,"widgetId":widget,"lease":lease});
        let mut chat_lease =
            request(open(&chat, &chat_hash, 1, true), "plugin-open")["lease"].clone();
        assert_eq!(chat_lease.as_str().unwrap().len(), 64);
        if first {
            let mut call = use_session("plugincall", chat_id, 1, &chat_lease);
            call["value"] = r#"{"operation":"friend_list","after":null}"#.into();
            let refused = request(call, "plugin-denied");
            assert!(refused.get("value").is_none());
        }
        if let Some(old_lease) = &old {
            assert_ne!(old_lease, &chat_lease);
            request(
                use_session("pluginprofile", chat_id, 1, old_lease),
                "plugin-denied",
            );
        }
        if first {
            assert_eq!(
                request(
                    serde_json::json!({"operation":"setnickname","nickname":"Test profile"}),
                    "nickname",
                )["accepted"],
                true
            );
        }
        let profile = request(
            use_session("pluginprofile", chat_id, 1, &chat_lease),
            "plugin-profile",
        );
        assert_eq!(profile["nickname"], "Test profile");
        assert_eq!(profile["present"], false);
        if first {
            request(open(&peer, &peer_hash, 2, true), "plugin-denied");
            let peer_lease =
                request(open(&peer, &peer_hash, 2, false), "plugin-open")["lease"].clone();
            assert_ne!(chat_lease, peer_lease);
            request(
                use_session("pluginprofile", peer_id, 2, &peer_lease),
                "plugin-denied",
            );
            request(
                use_session("pluginprofile", peer_id, 2, &chat_lease),
                "plugin-denied",
            );
            assert_eq!(
                request(open(&chat, &chat_hash, 1, true), "plugin-open")["lease"],
                chat_lease
            );
            request(open(&chat, &chat_hash, 3, true), "plugin-denied");
            request(
                use_session("pluginclose", peer_id, 2, &chat_lease),
                "plugin-denied",
            );
            request(
                use_session("plugincheck", chat_id, 3, &chat_lease),
                "plugin-denied",
            );
            request(
                serde_json::json!({"operation":"pluginforeground","foreground":false}),
                "plugin-foreground",
            );
            request(
                use_session("plugincheck", peer_id, 2, &peer_lease),
                "plugin-denied",
            );
            request(open(&peer, &peer_hash, 2, false), "plugin-denied");
            request(
                use_session("plugincheck", chat_id, 1, &chat_lease),
                "plugin-current",
            );
            request(
                serde_json::json!({"operation":"pluginforeground","foreground":true}),
                "plugin-foreground",
            );
            let reopened =
                request(open(&peer, &peer_hash, 2, false), "plugin-open")["lease"].clone();
            assert_ne!(reopened, peer_lease);
            request(
                use_session("pluginclose", chat_id, 1, &chat_lease),
                "plugin-closed",
            );
            request(
                use_session("pluginprofile", chat_id, 1, &chat_lease),
                "plugin-denied",
            );
            request(
                use_session("plugincheck", peer_id, 2, &reopened),
                "plugin-current",
            );
            let newly_opened =
                request(open(&chat, &chat_hash, 1, true), "plugin-open")["lease"].clone();
            assert_ne!(newly_opened, chat_lease);
            chat_lease = newly_opened;
        }
        old = Some(chat_lease);
        if index == 3 {
            supervisor.stop_authority();
            sequence += 1;
            let mut check = use_session("plugincheck", chat_id, 1, old.as_ref().unwrap());
            check["sequence"] = sequence.into();
            send(&mut channel, &check);
            assert!(receive(&mut channel, 2).is_err());
            end(child, false);
            assert_eq!(end(server, false).stderr, b"current_unavailable\n");
            break;
        }
        let orderly = index != 1;
        if orderly {
            request(serde_json::json!({"operation":"logout"}), "logged-out");
        }
        drop(channel);
        end(child, orderly);
        end(server, orderly);
    }
}
