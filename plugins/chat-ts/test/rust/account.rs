use super::*;
use crate::{
    current::Authority,
    test_support::{chat::chat_engine_with_lifetime, current::serve_mailbox_with_limit, peer_pki},
};
use ekdys_peer::{
    Control, Listener, PasswordClient, PasswordServer, Revocations,
    account::{live, password, plugins},
};
use ekdys_storage::{Context, Limits, SealedKey};
use serde_json::{Value, json};

#[path = "account/cli.rs"]
mod cli;

const CHAT: &str = "dev.ekdys.chat-ts";
const TEXT: &str = "Synthetic message";
const GROUP: &str = "dddddddddddddddddddddddddddddddd";

fn transport(pki: &peer_pki::Pki) -> PasswordServer {
    let chain = pki.chain(1);
    let key = pki.key(1);
    let mut input = Zeroizing::new(vec![127, 0, 0, 1]);
    for size in [chain.len(), key.len()] {
        input.extend_from_slice(&u32::try_from(size).unwrap().to_be_bytes());
    }
    input.extend_from_slice(chain);
    input.extend_from_slice(&key);
    PasswordServer::read_local(&mut input.as_slice()).unwrap()
}

#[track_caller]
fn value(reply: plugins::CallReply, committed: bool) -> Value {
    match (reply, committed) {
        (plugins::CallReply::Committed(body), true) | (plugins::CallReply::Read(body), false) => {
            ekdys_core::parse_json(&body).unwrap()
        }
        _ => panic!("unexpected chat result"),
    }
}

fn exercise_chat(
    step: usize,
    peer: &str,
    sender_name: &str,
    mut call: impl FnMut(Value) -> Result<plugins::CallReply, &'static str>,
) -> Result<(), &'static str> {
    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    let long_body = || "\\".repeat(576);
    let group_history = || json!({"operation":"history","group":GROUP,"before":null});
    let private_history = || json!({"operation":"history","peer":peer,"before":null});
    match step {
        0 => {
            let request = call(json!({"operation":"friend_request","peer":peer}))?;
            assert_eq!(value(request, true)["invitation"], 1);
            let create =
                call(json!({"operation":"group_create","group":GROUP,"name":"Test group"}))?;
            assert_eq!(value(create, true)["role"], "owner");
            let settings =
                call(json!({"operation":"group_join_settings","group":GROUP,"enabled":true}))?;
            assert_eq!(value(settings, true), json!({"joinRequestsEnabled":true}));
        }
        1 => {
            assert!(matches!(
                call(private_history())?,
                plugins::CallReply::Rejected
            ));
            assert!(matches!(
                call(group_history())?,
                plugins::CallReply::Rejected
            ));
            let friend = call(json!({"operation":"friend_accept","peer":peer,"invitation":1}))?;
            assert_eq!(value(friend, true)["friendship"], 1);
            let join = call(json!({"operation":"group_join_request","group":GROUP}))?;
            assert_eq!(
                value(join, true),
                json!({"status":"requested","invitation":1})
            );
            assert!(matches!(
                call(group_history())?,
                plugins::CallReply::Rejected
            ));
        }
        2 => {
            let pending = call(json!({"operation":"group_pending","group":GROUP,"after":0}))?;
            let mut pending = value(pending, false);
            assert!(
                pending
                    .as_object_mut()
                    .unwrap()
                    .remove("accountNames")
                    .is_some()
            );
            assert_eq!(
                pending,
                json!({"joinRequestsEnabled":true,"entries":[{"status":"requested","peer":peer,"invitation":1}],"nextAfter":null})
            );
            let approval = call(json!({
                "operation":"group_join_review", "group":GROUP, "peer":peer,
                "invitation":1, "approved":true
            }))?;
            assert_eq!(value(approval, true), json!({"status":"approved"}));
            let open = call(json!({"operation":"open","peer":peer}))?;
            assert_eq!(
                value(open, true),
                json!({"messages":[],"nextBefore":null,"nextAfter":null,
                    "latestSequence":null,"readThrough":0,"unreadCount":0,"formatMask":191,"maxBytes":1_073_741_824,"maxCount":4})
            );
            for (target, body) in [
                (json!({"peer":peer}), TEXT.to_owned()),
                (json!({"group":GROUP}), long_body()),
            ] {
                let mut send = json!({"operation":"send","token":TOKEN,"text":body});
                send.as_object_mut()
                    .unwrap()
                    .extend(target.as_object().unwrap().clone());
                let receipt = value(call(send.clone())?, true);
                assert!(receipt["accountNames"].as_object().is_some_and(|names| {
                    names.len() == 1
                        && names
                            .values()
                            .next()
                            .is_some_and(|name| name == sender_name)
                }));
                let sent_at = receipt["sentAt"].as_u64().filter(|time| *time > 0).unwrap();
                assert_eq!(receipt["sequence"], 1);
                assert!(sent_at > 0);
                assert_eq!(value(call(send)?, false), receipt);
            }
        }
        3 => {
            let window = value(call(json!({"operation":"open","peer":peer}))?, false);
            assert_eq!(window["messages"][0]["text"], TEXT);
            assert_eq!(window["accountNames"][peer], sender_name);
            assert_eq!(window["readThrough"], 0);
            assert_eq!(window["unreadCount"], 1);
            let body = long_body();
            let send = json!({
                "operation":"send", "group":GROUP, "token":"2".repeat(32),
                "text":body, "replyTo":1, "quote":{"start":0,"end":9}
            });
            assert_eq!(value(call(send)?, true)["sequence"], 2);
            let mut before = Value::Null;
            for sequence in [2, 1] {
                let page = value(
                    call(json!({
                        "operation":"conversation_window","group":GROUP,"before":before
                    }))?,
                    false,
                );
                assert_eq!(page["messages"].as_array().unwrap().len(), 1);
                assert_eq!(page["messages"][0]["sequence"], sequence);
                assert_eq!(page["messages"][0]["text"], body);
                if sequence == 2 {
                    assert_eq!(page["messages"][0]["reference"]["text"], "\\".repeat(9));
                }
                before = page["nextBefore"].clone();
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

struct ChatFixture<'a> {
    owner: &'a mut UserDirectory,
    engine: &'a mut crate::engine::Engine,
    pki: &'a peer_pki::Pki,
    listener: &'a Listener,
    control: &'a MailControl<'a>,
    policy: &'a PluginSessionPolicy,
    package: [u8; 32],
    bundle: &'a Path,
    users: [&'a str; 2],
    passwords: [&'a str; 2],
    selected: [password::UserSelection; 2],
    unrelated: [u8; 32],
}

impl ChatFixture<'_> {
    fn serve(&mut self, transport: PasswordServer) -> Result<(), &'static str> {
        let lifetime = live::Lifetime::new(Instant::now());
        let network = Control::for_live(&lifetime, &|| false);
        self.owner.serve_directory_application_session(
            self.listener,
            transport,
            &network,
            self.control,
            self.policy,
            PluginApplication::new(self.engine, self.package, CHAT, "chat"),
        )
    }
}

fn with_chat_application(run: impl FnOnce(&mut ChatFixture<'_>)) {
    with_chat_application_limits(
        Limits::new(16, 524288).unwrap(),
        512,
        Duration::from_secs(25),
        run,
    );
}

fn with_chat_application_limits(
    limits: Limits,
    admissions: usize,
    lifetime: Duration,
    run: impl FnOnce(&mut ChatFixture<'_>),
) {
    let directory = Directory::new();
    let authority_directory = Directory::new();
    let store_directory = Directory::new();
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + lifetime, &cancelled);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let (alice, alice_password) = activate(&mut owner, &mut mail, "alice@example.test", &control);
    let (bob, bob_password) = activate(&mut owner, &mut mail, "bob@example.test", &control);
    let selected = [&alice, &bob].map(|user| owner.select_user(user, &control).unwrap());
    let mut engine =
        chat_engine_with_lifetime([&alice, &bob], lifetime.max(Duration::from_secs(60)));
    let context = Context::new([7; 16], CHAT, "chat:private", limits).unwrap();
    let root = Zeroizing::new([27; 32]);
    let sealed = SealedKey::generate(root.clone(), &context, 1).unwrap();
    let key = SealedKey::open(sealed.as_bytes(), &sealed.hash(), root, &context, 1).unwrap();
    engine
        .create_storage(&store_directory.0.join("chat.db"), key, context)
        .unwrap();

    let pki = peer_pki::Pki::new();
    let mut authority = Authority::initialize(
        &authority_directory.path(),
        owner.current_selection(&control).unwrap(),
        Zeroizing::new([0x58; 32]),
        &|| Ok(()),
    )
    .unwrap();
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/chat-ts/dist/client");
    let package = *ekdys_package::Package::read(&bundle).unwrap().sha256();
    let unrelated = [8; 32];
    let mut policy = vec![2];
    policy.extend(package);
    policy.push(0b10); // Only this exact package can read the parent profile.
    policy.extend(plugins::open_payload(&unrelated, false));
    let policy = PluginSessionPolicy::read(&mut policy.as_slice()).unwrap();
    let network = Control::new(Instant::now(), &|| false);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    // The full journey spends authority admissions on each authenticated fragment.
    serve_mailbox_with_limit(
        &mut authority,
        &pki,
        admissions,
        lifetime + Duration::from_secs(5),
        |current| {
            owner.bind_current_authority(current, &control).unwrap();
            run(&mut ChatFixture {
                owner: &mut owner,
                engine: &mut engine,
                pki: &pki,
                listener: &listener,
                control: &control,
                policy: &policy,
                package,
                bundle: &bundle,
                users: [&alice, &bob],
                passwords: [&alice_password, &bob_password],
                selected,
                unrelated,
            });
        },
    );
    engine.close().unwrap();
    owner.close().unwrap();
    authority.close().unwrap();
}

#[test]
#[ignore = "requires the built chat package and actual worker"]
fn ordinary_account_connection_carries_private_chat_requests() {
    with_chat_application(|fixture| {
        let address = fixture.listener.local_addr().unwrap();
        let pki = fixture.pki;
        let package = fixture.package;
        let unrelated = fixture.unrelated;
        let transport = transport(pki);
        let client = PasswordClient::new(
            &pki.pin(1),
            &pki.root,
            Revocations::new(&peer_pki::hash(&pki.crls), &pki.crls).unwrap(),
            true,
        )
        .unwrap();
        let mut previous = None;
        for step in 0..4 {
            let side = step % 2;
            let peer = fixture.users[1 - side];
            let identity = fixture.selected[side].clone();
            let password = fixture.passwords[side];
            let old = previous.as_deref();
            previous = std::thread::scope(|threads| {
                let request = threads.spawn(|| {
                    let lifetime = live::Lifetime::new(Instant::now());
                    let network = Control::for_live(&lifetime, &|| false);
                    client.converse(address, "peer.ekdys.test", &network, |wire| {
                        password::login_public(
                            wire,
                            &identity,
                            password::Credential::Password(secret(password)),
                            |session| {
                                let lease = session.open_plugin(&package, false)?.lease().unwrap();
                                let name = ["示例甲", "示例乙"][side];
                                let profile = session.plugin_profile(&package, &lease)?.unwrap();
                                let default_name =
                                    format!("User-{}", encode_hex(&identity.user[..4]));
                                assert_eq!(
                                    &*profile.nickname,
                                    if step < 2 { &default_name } else { name }
                                );
                                if step < 2 {
                                    assert!(!session.set_nickname("管\u{200b}理员")?);
                                    assert!(!session.set_nickname("Administrator")?);
                                    assert!(session.set_nickname(name)?);
                                }
                                let list = r#"{"operation":"friend_list","after":null}"#;
                                exercise_chat(step, peer, "示例甲", |payload| {
                                    session.call_plugin(&package, &lease, &payload.to_string())
                                })?;
                                if step == 3
                                    && let Some(stale) = old
                                {
                                    assert!(matches!(
                                        session.call_plugin(&package, stale, list)?,
                                        plugins::CallReply::Denied
                                    ));
                                }
                                if step == 0 {
                                    let other =
                                        session.open_plugin(&unrelated, false)?.lease().unwrap();
                                    assert!(session.plugin_profile(&unrelated, &other)?.is_none());
                                    assert!(session.plugin_profile(&package, &other)?.is_none());
                                    assert!(matches!(
                                        session.call_plugin(&unrelated, &other, list)?,
                                        plugins::CallReply::Denied
                                    ));
                                    assert!(matches!(
                                        session.call_plugin(&package, &other, list)?,
                                        plugins::CallReply::Denied
                                    ));
                                    session.set_plugin_foreground(false)?;
                                    assert!(session.plugin_profile(&package, &lease)?.is_none());
                                    assert!(matches!(
                                        session.call_plugin(&package, &lease, list)?,
                                        plugins::CallReply::Denied
                                    ));
                                    session.set_plugin_foreground(true)?;
                                    let restored =
                                        session.open_plugin(&package, false)?.lease().unwrap();
                                    assert!(session.close_plugin(&package, &restored)?);
                                    assert!(matches!(
                                        session.call_plugin(&package, &restored, list)?,
                                        plugins::CallReply::Denied
                                    ));
                                }
                                session.logout()?;
                                Ok(lease)
                            },
                        )
                    })
                });
                fixture.serve(transport.clone()).unwrap();
                Some(request.join().unwrap().unwrap())
            });
        }
        assert_eq!(
            fixture
                .engine
                .request_floor(&crate::subjects::account_subject(fixture.users[0]).unwrap())
                .unwrap(),
            10
        );
        assert_eq!(
            fixture
                .engine
                .request_floor(&crate::subjects::account_subject(fixture.users[1]).unwrap())
                .unwrap(),
            9
        );
    });
}

#[test]
#[ignore = "requires the built chat package and actual worker"]
fn account_contact_search_projects_current_custom_avatar() {
    with_chat_application(|fixture| {
        use ekdys_peer::account::avatar;
        use ekdys_peer::account::management::ProfileModeration;
        let active = fixture.owner.active().unwrap();
        let profiles = profile::Profiles::from(active);
        let policy = profiles
            .manage(&ProfileModeration::Policy, &active.users, &|| Ok(()))
            .unwrap();
        profiles
            .manage(
                &ProfileModeration::Configure {
                    scope: policy["scope"].as_str().unwrap().to_owned(),
                    revision: 0,
                    avatar_review: true,
                    nickname_filter: true,
                    words: vec!["synthetic".into()],
                },
                &active.users,
                &|| Ok(()),
            )
            .unwrap();
        let address = fixture.listener.local_addr().unwrap();
        let client = PasswordClient::new(
            &fixture.pki.pin(1),
            &fixture.pki.root,
            Revocations::new(&peer_pki::hash(&fixture.pki.crls), &fixture.pki.crls).unwrap(),
            true,
        )
        .unwrap();
        let package = fixture.package;
        let transport = transport(fixture.pki);
        let subject = fixture.users[0];
        for (side, identity) in fixture.selected.clone().into_iter().enumerate() {
            let password = fixture.passwords[side];
            std::thread::scope(|threads| {
                let request = threads.spawn(|| {
                    let lifetime = live::Lifetime::new(Instant::now());
                    let network = Control::for_live(&lifetime, &|| false);
                    client.converse(address, "peer.ekdys.test", &network, |wire| {
                        password::login_public(
                            wire,
                            &identity,
                            password::Credential::Password(secret(password)),
                            |session| {
                                if side == 0 {
                                    let mut pixels = [0; avatar::FRAME_BYTES];
                                    pixels[1] = 100;
                                    let (rgba, remainder) = pixels[2..].as_chunks_mut::<4>();
                                    assert!(remainder.is_empty());
                                    rgba.fill([255, 0, 0, 255]);
                                    assert_eq!(session.set_avatar(&pixels)?, Some(false));
                                    assert!(session.profile()?.pixels.is_none());
                                    assert!(session.set_nickname("River")?);
                                    assert!(!session.set_nickname("Ｓy NthEtic-Name")?);
                                    assert_eq!(session.profile()?.nickname.as_str(), "River");
                                } else {
                                    let lease =
                                        session.open_plugin(&package, false)?.lease().unwrap();
                                    let query = json!({"operation":"friend_status","peer":subject});
                                    let reply = value(
                                        session.call_plugin(
                                            &package,
                                            &lease,
                                            &query.to_string(),
                                        )?,
                                        false,
                                    );
                                    assert_eq!(reply["status"], "none");
                                    assert!(reply["accountNames"][subject].is_string());
                                    let portrait =
                                        reply[avatar::PREVIEWS_FIELD][subject].as_str().unwrap();
                                    assert_eq!(
                                        data_encoding::BASE64.decode(portrait.as_bytes()).unwrap(),
                                        vec![0xe0; avatar::PREVIEW_BYTES],
                                    );
                                }
                                session.logout()
                            },
                        )
                    })
                });
                fixture.serve(transport.clone()).unwrap();
                request.join().unwrap().unwrap();
            });
            if side == 0 {
                let active = fixture.owner.active().unwrap();
                let profiles = profile::Profiles::from(active);
                let queue = profiles
                    .manage(
                        &ProfileModeration::Queue { after: None },
                        &active.users,
                        &|| Ok(()),
                    )
                    .unwrap();
                let id = queue["items"][0]["submission"].as_str().unwrap();
                profiles
                    .manage(
                        &ProfileModeration::Decide {
                            user: subject.into(),
                            submission: id.into(),
                            approve: true,
                        },
                        &active.users,
                        &|| Ok(()),
                    )
                    .unwrap();
            }
        }
    });
}
