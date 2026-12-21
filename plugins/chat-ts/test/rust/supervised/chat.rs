//! Exercise chat administration through the actual encrypted management entry.
use super::*;
use ekdys_core::{Capability, Consent, Host};
use ekdys_peer::account::announcement::{Change, Style, Trigger};
use ekdys_peer::account::management::{
    PluginCommand, PluginRole, PluginStorage, PluginStorageOperation, PluginTarget,
};
use ekdys_server::accounts::announcements::Announcements;
use ekdys_server::bootstrap::storage::{StorageReference, StorageReferencePlan};
use ekdys_storage::{Context, Limits, Store};
use serde_json::{Value, json};

pub(super) const STORAGE_ROOT: [u8; 32] = [31; 32];

#[test]
#[ignore = "requires same-source CLI, worker and built chat server package"]
fn actual_cli_administers_chat_in_a_supervised_encrypted_store() {
    administer_chat(false);
}

#[test]
#[ignore = "requires same-source CLI, worker and built chat server package"]
fn administrator_supervises_chat_with_shared_registration() {
    administer_chat(true);
}

fn administer_chat(with_registration: bool) {
    use ekdys_peer::account::registration;
    let cli = selected_path("EKDYS_TEST_CLI");
    let worker = selected_path("EKDYS_STORAGE_TEST_WORKER");
    let application = selected_path("EKDYS_TEST_CHAT_SERVER");
    let package = ekdys_package::Package::read(&application).unwrap();
    let manifest = package.manifest();
    let first = format!("user:{}", "1".repeat(32));
    let second = format!("user:{}", "2".repeat(32));
    let (deployment, reference) = chat_deployment(&package, &[&first, &second], None);
    let (files, hash) = current_manifest(chat_control_files(&deployment, &reference.0));
    let pki = pki::Pki::new();
    let registration = with_registration.then(|| {
        use ekdys_server::accounts::{
            mail::MailControl,
            users::{UserDirectory, UserDirectoryKey},
        };
        let directory = crate::accounts::Directory::new();
        let user = crate::accounts::devices::fixture(&directory);
        let cancelled = AtomicBool::new(false);
        let control = MailControl::new(Instant::now() + Duration::from_secs(5), &cancelled);
        let mut owner = UserDirectory::open(
            &directory.path(),
            &"a".repeat(64),
            user["recordHash"].as_str().unwrap(),
            UserDirectoryKey::new(Zeroizing::new([7; 32])).unwrap(),
            &control,
        )
        .unwrap();
        let selected = owner.current_selection(&control).unwrap();
        owner.close().unwrap();
        (
            directory,
            user,
            registration_fixture::RegistrationFixture::new(&pki),
            selected,
        )
    });
    let mut serve = chat_service_plan(
        &deployment,
        &reference,
        (1, &hash, 60),
        &worker,
        &application,
    );
    if let Some((directory, user, mail, _)) = &registration {
        let mut prefix = vec![
            "--plugin-account".into(),
            directory.path().to_str().unwrap().into(),
            "a".repeat(64),
            user["recordHash"].as_str().unwrap().into(),
            hex(package.sha256()),
            "chat".into(),
        ];
        prefix.push("--publish-services".into());
        prefix.extend(mail.arguments());
        serve.splice(..0, prefix);
    }
    let plan = json!({"serve":serve,"publication":null});
    let administrator = crate::accounts::Directory::new();
    let admin_state = crate::accounts::Directory::new();
    let files_state = crate::accounts::Directory::new();
    let secret = initialize_administrator(&administrator, &[13; 32]);
    let admin: Value = serde_json::from_slice(&secret).unwrap();
    let announcements_dir = crate::accounts::Directory::new();
    let announcements_path = announcements_dir.path().with_file_name("announcement.enc");
    let announcement_key = || Zeroizing::new([61; 32]);
    Announcements::initialize(&announcements_path, &"a".repeat(64), announcement_key()).unwrap();
    use PluginStorageOperation::{ClearCache, DeleteData, Inspect};
    let storage = |sha256, operation| {
        Action::PluginStorage(PluginStorage {
            target: PluginTarget {
                role: PluginRole::Application,
                generation: 1,
                sha256,
            },
            operation,
            revision: (operation == DeleteData).then(|| "1".to_owned()),
        })
    };
    let mut actions = vec![
        Action::Announcement(Change::Create {
            style: Style::Dialog,
            text: "Fixture maintenance".into(),
            trigger: Trigger::Immediate,
            at: None,
            recipients: None,
            title: "Fixture maintenance".into(),
        }),
        Action::Announcement(Change::List),
        Action::Announcement(Change::Remove { id: String::new() }),
        Action::Start,
        Action::OpenStorage,
        Action::ApproveApplication,
        Action::ApproveStorageRead,
        Action::ApproveStorageWrite,
        Action::StartApplication,
        Action::Status,
        plugin_command(
            &manifest.name,
            json!({"operation":"word_add","value":"fixture"}),
        ),
        storage(hex(package.sha256()), Inspect),
        storage(hex(package.sha256()), ClearCache),
        storage(hex(package.sha256()), DeleteData),
        plugin_command(&manifest.name, json!({"operation":"policy"})),
        plugin_command(&manifest.name, json!({"operation":"account_list"})),
        plugin_command(&manifest.name, json!({"operation":"mute","value":first})),
        plugin_command(&manifest.name, json!({"operation":"mute_states"})),
        plugin_command(&manifest.name, json!({"operation":"unmute","value":first})),
        plugin_command(&manifest.name, json!({"operation":"group_list"})),
        Action::StopApplication,
        storage(hex(package.sha256()), Inspect),
        storage(hex(package.sha256()), DeleteData),
        Action::StartApplication,
        plugin_command(&manifest.name, json!({"operation":"policy"})),
        Action::Stop,
    ];
    if with_registration {
        let after_start = actions
            .iter()
            .position(|action| *action == Action::Start)
            .unwrap()
            + 1;
        actions.splice(
            after_start..after_start,
            [
                Action::Registration(registration::Change::GetPolicy),
                Action::Registration(registration::Change::GetMailSender),
                Action::Registration(registration::Change::SetMailSender {
                    revision: 1,
                    sender: registration::MailSender {
                        mailbox: "changed@example.test".into(),
                        authorization: Zeroizing::new("fixture-smtp-authorization".into()),
                    },
                }),
                Action::Registration(registration::Change::GetMailSender),
                Action::Registration(registration::Change::List { after: None }),
                Action::Registration(registration::Change::Decide {
                    id: String::new(),
                    approved: true,
                }),
            ],
        );
    } else {
        // The registration scenario already consumes its full management request budget.
        let status = actions.iter().position(|a| *a == Action::Status).unwrap();
        actions.insert(status + 1, Action::Logs(Default::default()));
    }
    let (stream, input) = crate::supervision::private_channel();
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let mut channel = BufReader::new(stream);
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .args([
            "--serve-admin",
            administrator.path().to_str().unwrap(),
            &"a".repeat(64),
            admin["recordHash"].as_str().unwrap(),
            &actions.len().to_string(),
            "60",
            "--announcements",
            announcements_path.to_str().unwrap(),
        ])
        .env("EKDYS_SERVER_PORT", "0");
    if let Some((_, _, mail, _)) = &registration {
        command
            .arg("--registration-approvals")
            .arg(mail.approvals_path());
    }
    command.stdin(Stdio::from(OwnedFd::from(input)));
    let mut child =
        Some(ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap());
    channel.get_mut().write_all(&[13; 32]).unwrap();
    let offer = line(&mut channel);
    let _admin_current = Current::serve(
        Authority::initialize(
            &admin_state.path(),
            selection(&offer, admin["recordHash"].as_str().unwrap(), 1),
            Zeroizing::new([51; 32]),
            &|| Ok(()),
        )
        .unwrap(),
        &pki,
    );
    channel
        .get_mut()
        .write_all(&_admin_current.material)
        .unwrap();
    assert_eq!(line(&mut channel)["state"], "announcement-key-required");
    channel.get_mut().write_all(&*announcement_key()).unwrap();
    if let Some((_, _, mail, _)) = &registration {
        assert_eq!(
            line(&mut channel)["state"],
            "registration-approval-key-required"
        );
        channel.get_mut().write_all(&mail.keys()[..32]).unwrap();
    }
    frame(channel.get_mut(), &serde_json::to_vec(&plan).unwrap());
    channel.get_mut().write_all(&[127, 0, 0, 1, 0, 0]).unwrap();
    channel.get_mut().write_all(&decode(&pki.pin(0))).unwrap();
    channel.get_mut().write_all(&[127, 0, 0, 1]).unwrap();
    channel.get_mut().write_all(&pairing(&pki)).unwrap();
    let ready = line(&mut channel);
    assert_eq!(ready["state"], "management-ready");
    let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
    let registry = administrator.path().with_file_name("client");
    fs::DirBuilder::new().mode(0o700).create(&registry).unwrap();
    let path = registry.join("servers.enc");
    let initial = client::change(&cli, &path, None, None);
    let expected = client::change(
        &cli,
        &path,
        Some(&initial),
        Some(json!({
            "operation":"add", "id":"managed", "origin":format!("https://peer.ekdys.test:{}", address.port()),
            "address":"127.0.0.1", "certificate":pki.pin(1), "crl_sha256":pki::hash(&pki.crls),
            "roots":std::str::from_utf8(&pki.root).unwrap(), "crls":std::str::from_utf8(&pki.crls).unwrap()
        })),
    );
    let configuration = (path, expected);
    let mut files_current = None;
    let mut _accounts_current = None;
    let mut _mail_current = None;
    let mut accounts_instance = None;
    let mut registration_address = None;
    let mut registration_id = String::new();
    let mut rule_id = String::new();
    let mut storage_revision: Option<String> = None;
    let mut deleted_storage = false;
    for mut action in actions {
        if let Action::PluginStorage(storage) = &mut action
            && storage.operation == DeleteData
            && let Some(revision) = &storage_revision
        {
            storage.revision = Some(revision.clone());
        }
        if let Action::Announcement(Change::Remove { id }) = &mut action {
            id.clone_from(&rule_id);
        }
        if let Action::Registration(registration::Change::Decide { id, .. }) = &mut action {
            id.clone_from(&registration_id);
        }
        let result = std::thread::scope(|threads| {
            let remote = threads.spawn(|| cli_management(&cli, &configuration, json!({
                "server":"managed", "authority":offer["instance"], "deployment":"a".repeat(64),
                "user":admin["id"], "action":action, "password":admin["password"],
                "chain":std::str::from_utf8(pki.chain(0)).unwrap(), "key":std::str::from_utf8(&pki.key(0)).unwrap()
            }), &action, false));
            match &action {
                Action::Start => {
                    if let Some((_, user, mail, expected)) = &registration {
                        assert_eq!(line(&mut channel)["state"], "plugin-account-key-required");
                        frame(channel.get_mut(), &[7; 32]);
                        let offer = line(&mut channel);
                        assert_eq!(offer["owner"], "plugin-account");
                        assert_eq!(offer["recordHash"], user["recordHash"]);
                        accounts_instance = Some(offer["instance"].as_str().unwrap().to_owned());
                        assert_eq!(offer["currentHash"], hex(&expected.hash));
                        assert_eq!(offer["currentRevision"], expected.revision);
                        let selected = Selection {
                            instance: decode(accounts_instance.as_deref().unwrap())
                                .try_into()
                                .unwrap(),
                            ..*expected
                        };
                        let authority = crate::accounts::Directory::new();
                        let current = Current::serve(
                            Authority::initialize(
                                &authority.path(),
                                selected,
                                Zeroizing::new([53; 32]),
                                &|| Ok(()),
                            )
                            .unwrap(),
                            &pki,
                        );
                        let mut material = current.material.clone();
                        material.push(1);
                        material.extend(ekdys_peer::account::plugins::open_payload(
                            package.sha256(),
                            false,
                        ));
                        material.extend([127, 0, 0, 1, 0, 0, 127, 0, 0, 1]);
                        let key = pki.key(1);
                        for value in [pki.chain(1), &*key] {
                            material.extend((value.len() as u32).to_be_bytes());
                        }
                        material.extend(pki.chain(1));
                        material.extend(&*key);
                        frame(channel.get_mut(), &material);
                        assert_eq!(
                            line(&mut channel)["state"],
                            "registration-approval-key-required"
                        );
                        frame(channel.get_mut(), mail.keys());
                        let current_mail = mail.authority(&line(&mut channel), &pki);
                        let mut material = current_mail.material.clone();
                        material.extend([0, 0]);
                        frame(channel.get_mut(), &material);
                        _accounts_current = Some((current, authority));
                        _mail_current = Some(current_mail);
                    }
                    let mut body = String::new();
                    if channel.read_line(&mut body).unwrap() == 0 {
                        let (output, _) = child
                            .take()
                            .unwrap()
                            .finish(Duration::from_secs(5))
                            .unwrap();
                        panic!(
                            "supervisor closed before start: {}",
                            String::from_utf8_lossy(&output.stderr)
                        );
                    }
                    assert_eq!(
                        serde_json::from_str::<Value>(&body).unwrap()["state"],
                        "control-manifest-required"
                    );
                    frame(channel.get_mut(), &files);
                    let activation = line(&mut channel);
                    let current = Current::serve(
                        Authority::initialize(
                            &files_state.path(),
                            selection(&activation, &hash, 1),
                            Zeroizing::new([52; 32]),
                            &|| Ok(()),
                        )
                        .unwrap(),
                        &pki,
                    );
                    frame(channel.get_mut(), &current.material);
                    files_current = Some(current);
                    authenticate_control(&mut channel);
                    if registration.is_some() {
                        let ready = line(&mut channel);
                        assert_eq!(ready["state"], "account-plugins-ready");
                        assert_eq!(ready["instance"].as_str(), accounts_instance.as_deref());
                        let address = ready["registrationAddress"]
                            .as_str()
                            .unwrap()
                            .parse()
                            .unwrap();
                        registration_address = Some(address);
                        registration_fixture::pending_registration(
                            &pki,
                            address,
                            accounts_instance.as_deref().unwrap(),
                        );
                    }
                }
                Action::OpenStorage => open_storage(&mut channel),
                Action::ApproveApplication
                | Action::ApproveStorageRead
                | Action::ApproveStorageWrite => {
                    approve_control(&mut channel);
                }
                Action::Stop => {
                    if let Some((_, user, _, _)) = &registration {
                        let selected = line(&mut channel);
                        assert_eq!(selected["state"], "account-directory");
                        assert_eq!(selected["instance"].as_str(), accounts_instance.as_deref());
                        assert_eq!(selected["recordHash"], user["recordHash"]);
                        assert_eq!(selected["revision"], user["revision"]);
                    }
                    assert_eq!(line(&mut channel)["state"], "current-files");
                    assert_eq!(line(&mut channel)["state"], "stopped");
                }
                _ => {}
            }
            let receipt = remote.join().unwrap().unwrap();
            serde_json::from_slice::<Value>(&receipt).unwrap()
        });
        match action {
            Action::Registration(registration::Change::GetPolicy) => {
                assert_eq!(result, json!({"state": "configured", "required": true}));
            }
            Action::Registration(registration::Change::GetMailSender) => {
                assert_eq!(result["state"], "mail-sender");
                assert_eq!(result["revision"], 1);
                assert_eq!(result["configured"], false);
                assert_eq!(result.as_object().unwrap().len(), 5);
            }
            Action::Registration(registration::Change::SetMailSender { .. }) => {
                assert_eq!(
                    result,
                    json!({"state":"rejected","code":"registration_mail_sender_unverified"})
                );
            }
            Action::Registration(registration::Change::List { .. }) => {
                let applications = result["applications"].as_array().unwrap();
                assert_eq!(applications.len(), 1);
                assert_eq!(applications[0]["mailbox"], "chat-pending@example.test");
                registration_id = applications[0]["id"].as_str().unwrap().into();
            }
            Action::Registration(registration::Change::Decide { .. }) => {
                assert_eq!(result["approved"], true);
                registration_fixture::assert_registration_status(
                    &pki,
                    registration_address.unwrap(),
                    accounts_instance.as_deref().unwrap(),
                    ekdys_peer::account::email::Operation::RegistrationStatus,
                    registration::Status::Approved,
                );
            }
            Action::Status => {
                assert_eq!(result["announcements"], true);
                assert!(result["plugins"]["execution"]["count"].is_u64());
                assert!(result.get("history").is_none());
                assert_eq!(
                    result["plugins"]["application"],
                    json!({
                        "id":manifest.name, "state":"enabled", "call_error":null, "administration":true
                    })
                );
            }
            Action::Logs(_) => {
                assert_eq!(result["state"], "logs");
                let entries = result["entries"].as_array().unwrap();
                assert!(entries.len() > 8);
                for entry in entries {
                    assert_eq!(entry.as_object().unwrap().len(), 8);
                    assert!(entry["at"].is_u64() && entry["generation"].is_u64());
                    assert_ne!(entry["action"], "status");
                    assert_ne!(entry["action"], "announcement.list");
                    assert!(!entry.to_string().contains("Fixture maintenance"));
                }
            }
            Action::Announcement(operation) => {
                let reopened =
                    Announcements::open(&announcements_path, &"a".repeat(64), announcement_key())
                        .unwrap();
                assert!(
                    Announcements::open(&announcements_path, &"b".repeat(64), announcement_key())
                        .is_err()
                );
                assert!(
                    Announcements::open(
                        &announcements_path,
                        &"a".repeat(64),
                        Zeroizing::new([62; 32])
                    )
                    .is_err()
                );
                let retained = reopened.change(Change::List, &|| Ok(())).unwrap();
                match operation {
                    Change::Create { text, .. } => {
                        assert_eq!(result["state"], "created");
                        rule_id = result["id"].as_str().unwrap().into();
                        assert_eq!(
                            retained,
                            json!({"state":"listed","rules":[{
                                "id":rule_id,"style":"dialog","trigger":"immediate","at":null,"preview":text.chars().take(12).collect::<String>(),"recipientCount":null,"title":"Fixture maintenance"
                            }]})
                        );
                        assert!(
                            !fs::read_to_string(&announcements_path)
                                .unwrap()
                                .contains(&text)
                        );
                    }
                    Change::List => assert_eq!(result, retained),
                    Change::Remove { id } => {
                        assert_eq!(result, json!({"state":"removed","id":id}));
                        assert_eq!(retained, json!({"state":"listed","rules":[]}));
                    }
                }
            }
            Action::PluginStorage(storage) => {
                if storage.target.sha256 != hex(package.sha256()) {
                    assert_eq!(
                        result,
                        json!({"state":"rejected","code":"management_plugin_changed"})
                    );
                } else if storage.operation == DeleteData && storage_revision.is_none() {
                    assert_eq!(
                        result,
                        json!({"state":"rejected","code":"plugin_storage_in_use_or_changed"})
                    );
                } else {
                    assert_eq!(result["state"], "storage");
                    assert_eq!(result["cacheBytes"], 0);
                    assert_eq!(result["canClearCache"], true);
                    if storage.operation == DeleteData {
                        deleted_storage = true;
                        assert_eq!(result["dataBytes"], 0);
                        assert!(result["dataRevision"].is_null());
                    } else if deleted_storage {
                        assert_eq!(result["dataBytes"], 0);
                    } else {
                        assert!(result["dataBytes"].as_u64().is_some_and(|bytes| bytes > 0));
                        storage_revision = result["dataRevision"].as_str().map(str::to_owned);
                    }
                }
            }
            Action::Plugin(command) => {
                let operation: Value = serde_json::from_str(&command.value).unwrap();
                let body = result["value"].as_str().unwrap_or_else(|| {
                    panic!(
                        "management operation {} failed: {result}",
                        operation["operation"]
                    )
                });
                let value: Value = serde_json::from_str(body).unwrap();
                let (status, expected) = match operation["operation"].as_str().unwrap() {
                    "word_add" => ("committed", json!({"status":"updated"})),
                    "policy" => (
                        "read",
                        json!({"terms":if deleted_storage { vec![] } else { vec!["fixture"] },
                            "muted":[],"retractMinutes":5,"formats":["png","txt","csv","json","m4a","mp4","jpeg"],
                            "maxCount":4}),
                    ),
                    "account_list" => {
                        let mut entries = match &registration {
                            Some((_, user, _, _)) => {
                                vec![user["id"].as_str().unwrap(), admin["id"].as_str().unwrap()]
                            }
                            None => vec![first.as_str(), second.as_str()],
                        };
                        entries.sort_unstable();
                        ("read", json!({"entries":entries,"nextAfter":null}))
                    }
                    "mute" | "unmute" => ("committed", json!({"status":"updated"})),
                    "mute_states" => ("read", json!({"active":[first]})),
                    "group_list" => ("read", json!({"entries":[],"nextAfter":null})),
                    _ => unreachable!(),
                };
                assert_eq!(result["status"], status);
                assert_eq!(value, expected);
            }
            Action::Start => assert_eq!(result["state"], "ready"),
            Action::Stop => assert_eq!(result["state"], "stopped"),
            _ => assert_eq!(result, json!({"state":"completed"})),
        }
    }
    let (output, timed_out) = child
        .take()
        .unwrap()
        .finish(Duration::from_secs(5))
        .unwrap();
    assert!(!timed_out && output.status.success(), "{output:?}");
}

pub(super) fn authenticate_control(channel: &mut BufReader<UnixStream>) {
    assert_eq!(line(channel)["message"], "authorization_key_required");
    frame(channel.get_mut(), &KEY);
    let prompt = line(channel);
    let challenge = prompt["message"]
        .as_str()
        .unwrap()
        .strip_prefix("control_challenge ")
        .unwrap();
    let signature =
        ekdys_server::authorization::control::sign_control(&ADMINISTRATOR_SEED, challenge).unwrap();
    frame(
        channel.get_mut(),
        format!("authenticate {}\n", signature.signature).as_bytes(),
    );
    assert_eq!(line(channel)["message"], "control_authenticated");
}

pub(super) fn open_storage(channel: &mut BufReader<UnixStream>) {
    assert_eq!(
        line(channel),
        json!({"state":"storage-key-required","request":null})
    );
    frame(channel.get_mut(), &STORAGE_ROOT);
}

pub(super) fn approve_control(channel: &mut BufReader<UnixStream>) -> String {
    assert!(
        line(channel)["message"]
            .as_str()
            .unwrap()
            .starts_with("consent ")
    );
    frame(channel.get_mut(), b"yes\n");
    let proposal = line(channel);
    let mut fields = proposal["message"]
        .as_str()
        .unwrap()
        .split_ascii_whitespace();
    assert_eq!(fields.next(), Some("authorization_state_prepared"));
    let new_hash = fields.nth(1).unwrap();
    frame(
        channel.get_mut(),
        format!("commit authorization {new_hash}\n").as_bytes(),
    );
    new_hash.to_owned()
}

pub(super) fn chat_deployment(
    package: &ekdys_package::Package,
    accounts: &[&str],
    consumer: Option<&ekdys_package::Package>,
) -> (Deployment, (PathBuf, String)) {
    let manifest = package.manifest();
    let mut deployment = Deployment::new();
    deployment.payload["authorization"] = Value::Array(
        std::iter::once(package).chain(consumer).map(|package| json!({
            "id": package.manifest().name,
            "packageHash": hex(package.sha256()),
            "capabilities": package.manifest().permissions.iter().map(|p| p.capability).collect::<Vec<_>>()
        })).collect()
    );
    for (index, account) in accounts.iter().enumerate() {
        let subject = ekdys_server::subjects::account_subject(account).unwrap();
        deployment.payload["subjects"][index]["id"] = subject.into();
    }
    deployment.original = sign_policy(&deployment.fixture, &deployment.payload.to_string());
    deployment
        .fixture
        .write("credentials.json", &deployment.original.envelope, 0o600);
    deployment
        .fixture
        .write_checkpoint(&deployment.original.hash);
    let state_key = AuthorizationKey::new(Zeroizing::new(KEY));
    let trust =
        BootstrapTrust::from_hex(deployment.fixture.trusted_key(), &deployment.original.hash)
            .unwrap();
    let configuration = BootstrapConfiguration::from_json(
        std::str::from_utf8(&deployment.original.envelope).unwrap(),
        &trust,
    )
    .unwrap();
    let binding = configuration.authorization_state_binding().unwrap();
    deployment.state = deployment.state.with_file_name("chat");
    let initial =
        AuthorizationStateStore::initialize(&deployment.state, &state_key, &binding).unwrap();
    let mut store =
        AuthorizationStateStore::load(&deployment.state, &initial, &state_key, &binding).unwrap();
    let unlocked = store.prepare(false, &state_key).unwrap();
    store.commit(&unlocked, &state_key).unwrap();
    deployment.state_hash = store.expected_hash();
    drop(store);

    let reference = prepare_store(&deployment.fixture.0, manifest);
    (deployment, reference)
}

pub(super) fn chat_control_files(
    deployment: &Deployment,
    reference: &Path,
) -> [(PathBuf, &'static str); 4] {
    [
        (
            deployment.fixture.0.join("credentials.json"),
            "configuration",
        ),
        (deployment.fixture.checkpoint_path(), "checkpoint"),
        (deployment.state.clone(), "authorization-state"),
        (reference.to_owned(), "storage-reference"),
    ]
}

pub(super) fn chat_service_plan(
    deployment: &Deployment,
    reference: &(PathBuf, String),
    (revision, hash, seconds): (u64, &str, u16),
    worker: &Path,
    application: &Path,
) -> Vec<String> {
    let mut serve = service_plan(deployment, revision, hash, seconds);
    serve.truncate(15);
    serve.extend([
        worker.to_str().unwrap().into(),
        application.to_str().unwrap().into(),
    ]);
    serve.splice(
        6..6,
        [
            "--storage".into(),
            reference.0.to_str().unwrap().into(),
            reference.1.clone(),
        ],
    );
    serve
}

#[path = "chat_account.rs"]
pub(super) mod account;

pub(super) fn selected_path(name: &str) -> PathBuf {
    fs::canonicalize(std::env::var_os(name).unwrap_or_else(|| panic!("provide {name}"))).unwrap()
}

pub(super) fn plugin_command(plugin: &str, value: Value) -> Action {
    Action::Plugin(PluginCommand {
        plugin: plugin.into(),
        value: value.to_string(),
    })
}

fn prepare_store(directory: &Path, manifest: &ekdys_core::Manifest) -> (PathBuf, String) {
    let reference_dir = directory.join("chat-reference");
    let data_dir = directory.join("chat-storage");
    for path in [&reference_dir, &data_dir] {
        fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    }
    let context = Context::new(
        [73; 16],
        &manifest.name,
        "subject:chat",
        Limits::new(4096, 64 * 1024 * 1024).unwrap(),
    )
    .unwrap();
    let path = reference_dir.join("storage.json");
    let hash = StorageReferencePlan::new(&data_dir.join("chat.db"), context, 1)
        .unwrap()
        .create(&path, Zeroizing::new(STORAGE_ROOT))
        .unwrap();
    let reference = StorageReference::load(&path, &hash, &manifest.name).unwrap();
    let mut host = Host::new().unwrap();
    host.install(manifest.clone()).unwrap();
    for capability in [Capability::AppHandle, Capability::StorageWrite] {
        host.decide(
            &manifest.name,
            capability,
            Consent::Allow,
            Duration::from_secs(60),
        )
        .unwrap();
    }
    host.enable(&manifest.name).unwrap();
    let mut store = Store::create(
        reference.database_path(),
        reference.unseal(Zeroizing::new(STORAGE_ROOT)).unwrap(),
        reference.context().clone(),
        &host,
    )
    .unwrap();
    store.close().unwrap();
    (path, hash)
}

#[path = "chat_registration.rs"]
pub(super) mod registration_fixture;
