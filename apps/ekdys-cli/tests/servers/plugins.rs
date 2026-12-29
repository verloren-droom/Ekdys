//! Exercise the real private CLI against a bounded TLS protocol fixture.
use super::*;
use ekdys_peer::{
    Control as Network, Listener,
    account::{live, password, plugins},
};
use serde_json::{Value, json};

const REMOTE_LEASE: plugins::SessionId = [65; 32];
const OPERATION: &str = r#"{"operation":"conversation_list","after":null}"#;
const PROJECTION: &str = r#"{"entries":[],"nextAfter":null}"#;

fn run(lose_reply: bool) {
    let pki = Pki::new();
    let directory = Directory::new(&pki);
    let package_dir = package();
    let package = Package::read(&package_dir).unwrap();
    let package_id = &package.manifest().name;
    let digest = package.sha256();
    let network = Network::new(Instant::now(), &|| false);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();

    let mut registry = Registry::initialize(&directory.file(), PROFILE, key(), &control()).unwrap();
    commit(&mut registry, None);
    commit(
        &mut registry,
        Some(Change::Add(profile(
            &pki,
            "one",
            &format!("https://peer.ekdys.test:{}", address.port()),
        ))),
    );
    let selected = commit(&mut registry, Some(Change::Default(Some("one"))));
    registry.close().unwrap();
    let expected = selected["sha256"].as_str().unwrap();

    let password = "aa".repeat(32);
    let user = format!("user:{}", "33".repeat(16));
    let identity = password::UserSelection::new(&"11".repeat(32), &"22".repeat(32), &user).unwrap();
    std::thread::scope(|threads| {
        let task = threads.spawn(|| {
            let lifetime = live::Lifetime::new(Instant::now());
            lifetime.cap(Instant::now() + Duration::from_secs(20));
            let network = Network::for_live(&lifetime, &|| false);
            listener.converse(pki.pair(1, 0, live::SCOPE), &network, |conversation| {
                let received = password::UserSelection::parse(&conversation.receive()?)?;
                assert!(received == identity);
                conversation.send(&password::challenge(
                    &received,
                    &conversation.account_binding()?,
                )?)?;
                assert!(conversation.receive()?.as_slice() == password.as_bytes());
                conversation.send(&password::identity(&received)?)?;

                let mut sequence = ekdys_peer::account::session::CommandSequence::default();
                let (header, _) = sequence.accept(&conversation.receive_live()?, true)?;
                assert_eq!(header.opcode(), plugins::OPEN);
                assert_eq!(
                    *conversation.receive()?,
                    plugins::open_payload(digest, false)
                );
                let mut open = header.status(1).to_vec();
                open.extend(REMOTE_LEASE);
                conversation.send(&open)?;
                for reply in [
                    plugins::CallReply::Read(Zeroizing::new(PROJECTION.into())),
                    plugins::CallReply::Committed(Zeroizing::new("确认".into())),
                    plugins::CallReply::Rejected,
                    plugins::CallReply::Unknown,
                    plugins::CallReply::Denied,
                ] {
                    let frame = conversation.receive_live()?;
                    let (header, body) = sequence.accept(&frame, true)?;
                    assert_eq!(header.opcode(), plugins::CALL);
                    let (package, remote, operation) = plugins::parse_account_call(body, false)?;
                    assert_eq!(
                        (package, remote, operation),
                        (digest, &REMOTE_LEASE, OPERATION)
                    );
                    if lose_reply {
                        return Err("synthetic_account_reply_lost");
                    }
                    conversation.send_plugin_reply(header, reply)?;
                }
                let (header, _) = sequence.accept(&conversation.receive_live()?, true)?;
                assert_eq!(header.opcode(), plugins::CLOSE);
                let body = conversation.receive()?;
                assert_eq!(plugins::parse_session(&body)?, (digest, &REMOTE_LEASE));
                conversation.send(&header.status(1))?;
                let (logout, _) = sequence.accept(&conversation.receive_live()?, true)?;
                assert_eq!(logout.opcode(), 2);
                conversation.send(logout.bytes())
            })
        });

        let (mut channel, input) = UnixStream::pair().unwrap();
        channel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        channel
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"));
        command
            .args(["server", "connect-account"])
            .arg(directory.file())
            .args([PROFILE, expected])
            .stdin(Stdio::from(OwnedFd::from(input)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = Process(Some(command.spawn().unwrap()));
        drop(command);
        let cipher = LocalCipher::new(Zeroizing::new([9; 32]), PROFILE).unwrap();
        let binding = json!({
            "authority":"11".repeat(32), "deployment":"22".repeat(32), "user":user,
        });
        let mut login = binding.as_object().unwrap().clone();
        login.extend([
            ("operation".into(), json!("password")),
            ("password".into(), json!(password)),
            (
                "chain".into(),
                json!(std::str::from_utf8(pki.chain(0)).unwrap()),
            ),
            (
                "key".into(),
                json!(std::str::from_utf8(&pki.key(0)).unwrap()),
            ),
        ]);
        channel.write_all(&[9; 32]).unwrap();
        send_private(&mut channel, &cipher, &Value::Object(login));

        let mut sequence = 0;
        let mut reply = |mut request: Option<Value>, state, projection: Option<&str>| {
            if let Some(request) = request.as_mut() {
                sequence += 1;
                request["sequence"] = sequence.into();
                send_private(&mut channel, &cipher, request);
            }
            let response = read_private(&mut channel, &cipher);
            if state == "lost" {
                assert!(response.is_none());
                return Value::Null;
            }
            let (tag, response) = response.unwrap();
            assert_eq!(tag, 2);
            assert_eq!(response["state"], state);
            assert_eq!(response["sequence"], sequence);
            assert_eq!(response["id"], binding["user"]);
            assert_eq!(response["authority"], binding["authority"]);
            assert_eq!(response["deployment"], binding["deployment"]);
            assert_eq!(response["role"], "user");
            assert_eq!(response.get("value").and_then(Value::as_str), projection);
            assert_ne!(
                response["lease"],
                ekdys_core::encoding::encode_hex(&REMOTE_LEASE)
            );
            assert!(response.get("remote").is_none());
            response
        };
        reply(None, "logged-in", None);
        let open = reply(
            Some(json!({
                "operation":"pluginopen", "package":package_dir,
                "sha256":ekdys_core::encoding::encode_hex(digest), "widgetId":1, "background":false
            })),
            "plugin-open",
            None,
        );
        let lease = open["lease"].as_str().unwrap();
        assert_eq!(lease.len(), 64);
        let call = |plugin: &str, widget, lease: &str, value: &str| {
            Some(json!({
                "operation":"plugincall", "plugin":plugin, "widgetId":widget, "lease":lease, "value":value,
            }))
        };
        for bad in [
            call("dev.test.other", 1, lease, OPERATION),
            call(package_id, 2, lease, OPERATION),
            call(package_id, 1, &"00".repeat(32), OPERATION),
        ] {
            reply(bad, "plugin-denied", None);
        }
        reply(
            call(
                package_id,
                1,
                lease,
                &"字".repeat(plugins::MAX_CALL_BYTES / '字'.len_utf8() + 1),
            ),
            "plugin-rejected",
            None,
        );

        if lose_reply {
            reply(call(package_id, 1, lease, OPERATION), "lost", None);
        } else {
            for (state, projection) in [
                ("plugin-read", Some(PROJECTION)),
                ("plugin-committed", Some("确认")),
                ("plugin-rejected", None),
                ("plugin-unknown", None),
                ("plugin-denied", None),
            ] {
                reply(call(package_id, 1, lease, OPERATION), state, projection);
            }
            reply(
                Some(
                    json!({"operation":"pluginclose","plugin":package_id,"widgetId":1,"lease":lease}),
                ),
                "plugin-closed",
                None,
            );
            reply(call(package_id, 1, lease, OPERATION), "plugin-denied", None);
            reply(Some(json!({"operation":"logout"})), "logged-out", None);
        }
        let output = child.0.take().unwrap().wait_with_output().unwrap();
        assert!(output.stdout.is_empty());
        assert_eq!(output.status.success(), !lose_reply);
        if lose_reply {
            assert_eq!(output.stderr, b"account_plugin_call_unknown\n");
            assert!(task.join().unwrap().is_err());
        } else {
            assert!(output.stderr.is_empty());
            task.join().unwrap().unwrap();
        }
    });
}

#[test]
fn trusted_cli_routes_plugin_calls_through_only_the_current_lease() {
    run(false);
}

#[test]
fn trusted_cli_retires_connection_after_a_lost_plugin_receipt() {
    run(true);
}
