//! Disposable LAN administrator, supervised chat and account registration.
use super::chat::{
    authenticate_control, chat_control_files, chat_deployment, chat_service_plan, open_storage,
    plugin_command, registration_fixture::RegistrationFixture, selected_path,
};
use super::*;
use ekdys_peer::account::announcement::{Change, Style, Trigger};
use ekdys_peer::account::management::{PluginConfiguration, PluginRole, PluginTarget};
use ekdys_peer::account::registration;
use ekdys_server::accounts::announcements::Announcements;
use ekdys_server::accounts::registration::RegistrationApprovals;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use std::{
    io::Read,
    os::{fd::AsFd, unix::net::UnixListener},
};

#[path = "manual_accounts.rs"]
mod manual_accounts;
#[path = "manual_chat.rs"]
mod manual_chat;
use serde_json::{Value, json};

#[test]
#[ignore = "manual LAN fixture with a private output directory"]
fn temporary_administrator() {
    fixture(Scenario::Interactive);
}

#[test]
#[ignore = "LAN management budget with a private output directory"]
fn administrator_actions_share_one_retry_deadline() {
    fixture(Scenario::ExhaustBudget);
}

enum Scenario {
    Interactive,
    ExhaustBudget,
}

fn fixture(scenario: Scenario) {
    let exe = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    assert!(exe.is_absolute() && exe.is_file());
    let socket =
        PathBuf::from(std::env::var_os("EKDYS_TEST_ADMIN_SOCKET").expect("private socket"));
    let parent = socket.parent().unwrap();
    let directory = fs::symlink_metadata(parent).unwrap();
    assert!(parent.is_absolute() && directory.is_dir() && directory.mode() & 0o077 == 0);
    ekdys_executor::disable_process_dumps().expect("protect test secrets");
    let seconds = std::env::var("EKDYS_TEST_ADMIN_SECONDS").map_or(3600, |seconds| {
        seconds.parse::<u16>().expect("valid test duration")
    });
    assert!((10..=3600).contains(&seconds));
    let mailbox =
        std::env::var("EKDYS_TEST_ADMIN_MAILBOX").unwrap_or_else(|_| "admin@example.test".into());
    assert!(ekdys_peer::account::email::valid_mailbox(&mailbox));
    let user_mailbox = std::env::var("EKDYS_TEST_USER_MAILBOX")
        .unwrap_or_else(|_| crate::accounts::devices::FIXTURE_MAILBOX.into());
    assert!(ekdys_peer::account::email::valid_mailbox(&user_mailbox));
    run(
        &exe,
        &socket,
        parent,
        seconds,
        &mailbox,
        &user_mailbox,
        scenario,
    );
}

fn check_runtime_policy(operator: &impl Fn(&Action) -> Value) {
    use ekdys_peer::account::management::{RuntimePolicy, RuntimePolicyAction};
    use std::num::NonZeroU32;

    let read = Action::RuntimePolicy(RuntimePolicyAction::Read {});
    // The host may see a different CPU allocation between requests. Verify
    // the complete defaults separately from the persisted settings.
    let policy = |action: &Action| {
        let mut receipt = operator(action);
        let automatic = receipt.as_object_mut().unwrap().remove("defaults").unwrap();
        let expected = json!(ekdys_server::net::RuntimeLimits::default());
        assert!(
            automatic
                .as_object()
                .unwrap()
                .keys()
                .eq(expected.as_object().unwrap().keys())
        );
        serde_json::from_value::<RuntimePolicy>(automatic)
            .unwrap()
            .validate()
            .unwrap();
        receipt
    };
    let initial = policy(&read);
    let scope = initial["scope"].as_str().unwrap();
    let set = |scope: &str, revision, limits| {
        Action::RuntimePolicy(RuntimePolicyAction::Set {
            scope: scope.to_owned(),
            revision,
            limits,
        })
    };
    let limits = RuntimePolicy {
        workers: NonZeroU32::new(7),
        selection_workers: NonZeroU32::new(3),
        ..Default::default()
    };
    assert_eq!(initial, json!({"scope":scope, "revision":0, "limits":{}}));
    // Same revision, different directory. The failed edit must not advance it.
    let other = if scope.starts_with('0') { "1" } else { "0" }.repeat(scope.len());
    assert_eq!(
        operator(&set(&other, 0, limits))["code"],
        "runtime_policy_changed"
    );
    let saved = policy(&set(scope, 0, limits));
    assert_eq!(
        saved,
        json!({"scope":scope,"revision":1,"limits":{"workers":7,"selectionWorkers":3}})
    );
    assert_eq!(
        operator(&set(scope, 0, RuntimePolicy::default()))["code"],
        "runtime_policy_changed"
    );
    assert_eq!(policy(&read), saved);
    assert_eq!(
        policy(&set(scope, 1, RuntimePolicy::default())),
        json!({"scope":scope,"revision":2,"limits":{}})
    );
}

fn run(
    exe: &Path,
    socket: &Path,
    parent: &Path,
    seconds: u16,
    mailbox: &str,
    user_mailbox: &str,
    scenario: Scenario,
) {
    let local = std::env::var("EKDYS_TEST_LOCAL_ADDRESS")
        .ok()
        .map(|address| address.parse::<Ipv4Addr>().expect("exact IPv4"));
    let local = ekdys_server::net::Config::resolve_bind_address(local).expect("valid fixture IPv4");
    assert!(local.is_private());
    let additional_source = std::env::var("EKDYS_TEST_ADDITIONAL_CHAT_SOURCE")
        .ok()
        .map(|source| source.parse::<Ipv4Addr>().expect("exact IPv4"));
    let worker = selected_path("EKDYS_STORAGE_TEST_WORKER");
    let application = selected_path("EKDYS_TEST_CHAT_SERVER");
    let package = ekdys_package::Package::read(&application).unwrap();
    let chat = std::cell::RefCell::new(std::env::var_os("EKDYS_TEST_CHAT_CLIENT").map(|_| {
        manual_chat::ChatAccounts::new(selected_path("EKDYS_TEST_CHAT_CLIENT"), additional_source)
    }));
    let (mut deployment, reference) = chat_deployment(
        &package,
        &chat.borrow().as_ref().map_or_else(Vec::new, |c| c.users()),
        None,
    );
    let announcement_dir = crate::accounts::Directory::new();
    let announcement = announcement_dir.path().with_file_name("rules.enc");
    let pki = pki::Pki::new();
    let selected_mail = std::env::var_os("EKDYS_TEST_SMTP_ENDPOINT").map(PathBuf::from);
    let selected_roots = std::env::var_os("EKDYS_TEST_SMTP_ROOTS").map(PathBuf::from);
    assert_eq!(selected_mail.is_some(), selected_roots.is_some());
    let mail = chat.borrow().as_ref().map(|_| {
        RegistrationFixture::configured(
            &pki,
            mailbox,
            selected_mail.as_deref().zip(selected_roots.as_deref()),
        )
    });
    let mut mail_current = None;
    let mut prefix = chat
        .borrow()
        .as_ref()
        .map_or_else(Vec::new, |c| c.prefix(&announcement));
    if let Some(mail) = &mail {
        prefix.extend(mail.arguments());
    }
    let entries = chat_control_files(&deployment, &reference.0);
    let (mut files, mut hash) = current_manifest(entries.clone());
    let mut revision = 1;
    let mut files_current: Option<Current> = None;
    let files_state = crate::accounts::Directory::new();
    let make_plan = |deployment: &Deployment, revision, hash: &str| {
        let mut serve = prefix.clone();
        serve.extend(chat_service_plan(
            deployment,
            &reference,
            (revision, hash, 900),
            &worker,
            &application,
        ));
        serde_json::json!({
            "serve":serve,
            "publication":null
        })
    };
    let plan = make_plan(&deployment, revision, &hash);
    let directory = crate::accounts::Directory::new();
    let state_dir = crate::accounts::Directory::new();
    let registration_dir = crate::accounts::Directory::new();
    let users_dir = crate::accounts::Directory::new();
    let users_state_dir = crate::accounts::Directory::new();
    let registration_path = mail.as_ref().map_or_else(
        || registration_dir.path().with_file_name("approvals.enc"),
        RegistrationFixture::approvals_path,
    );
    let root = random_root();
    let announcement_key = random_root();
    let registration_key = mail
        .as_ref()
        .map_or_else(random_root, RegistrationFixture::approvals_key);
    let deployment_id = "a".repeat(64);
    let user_record = crate::accounts::devices::fixture_with_mailbox(&users_dir, user_mailbox);
    let user_id = user_record["id"].as_str().unwrap();
    let user_root =
        || ekdys_server::accounts::users::UserDirectoryKey::new(Zeroizing::new([7; 32])).unwrap();
    Announcements::initialize(&announcement, &deployment_id, announcement_key.clone()).unwrap();
    if mail.is_none() {
        RegistrationApprovals::initialize(
            &registration_path,
            &deployment_id,
            registration_key.clone(),
        )
        .unwrap();
    }
    let secret = initialize_administrator(&directory, &root);
    #[derive(serde::Deserialize)]
    struct Credential<'a> {
        #[serde(rename = "recordHash")]
        record_hash: &'a str,
        id: &'a str,
        password: &'a str,
    }
    let admin: Credential<'_> = serde_json::from_slice(&secret).unwrap();
    let (stream, input) = crate::supervision::private_channel();
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    let mut channel = BufReader::new(stream);
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .args([
            "--serve-admin",
            directory.path().to_str().unwrap(),
            &deployment_id,
            admin.record_hash,
            match scenario {
                Scenario::Interactive => "256",
                Scenario::ExhaustBudget => "1",
            },
            &seconds.to_string(),
            "--password-only",
            "--login-mailbox",
            "--announcements",
            announcement.to_str().unwrap(),
            "--registration-approvals",
            registration_path.to_str().unwrap(),
        ])
        .stdin(Stdio::from(OwnedFd::from(input)));
    let expires = Instant::now() + Duration::from_secs(seconds.into());
    let cancelled = AtomicBool::new(false);
    let control = ekdys_server::accounts::mail::MailControl::new(expires, &cancelled);
    let mut user_owner = ekdys_server::accounts::users::UserDirectory::open(
        &users_dir.path(),
        &deployment_id,
        user_record["recordHash"].as_str().unwrap(),
        user_root(),
        &control,
    )
    .unwrap();
    user_owner
        .open_announcements(&announcement, announcement_key.clone())
        .unwrap();
    let user_selection = user_owner.current_selection(&control).unwrap();
    let users_current = Current::serve_until(
        Authority::initialize(
            &users_state_dir.path(),
            user_selection,
            random_root(),
            &|| Ok(()),
        )
        .unwrap(),
        &pki,
        expires,
    );
    let managed_directory = chat.borrow().is_some();
    if managed_directory {
        command.arg("--managed-user-directory");
    } else {
        command.args([
            "--user-directory",
            users_dir.path().to_str().unwrap(),
            &hex(&user_selection.instance),
        ]);
    }
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    channel.get_mut().write_all(&*root).unwrap();
    let offer = line(&mut channel);
    let instance = offer["instance"].as_str().unwrap();
    let selected = selection(&offer, admin.record_hash, 1);
    let authority =
        Authority::initialize(&state_dir.path(), selected, random_root(), &|| Ok(())).unwrap();
    let current = Current::serve_until(authority, &pki, expires);
    channel.get_mut().write_all(&current.material).unwrap();
    assert_eq!(line(&mut channel)["state"], "login-mailbox-required");
    frame(channel.get_mut(), mailbox.as_bytes());
    assert_eq!(line(&mut channel)["state"], "announcement-key-required");
    channel.get_mut().write_all(&*announcement_key).unwrap();
    assert_eq!(
        line(&mut channel)["state"],
        "registration-approval-key-required"
    );
    channel.get_mut().write_all(&*registration_key).unwrap();
    if !managed_directory {
        assert_eq!(line(&mut channel)["state"], "user-directory-key-required");
        channel.get_mut().write_all(&[7; 32]).unwrap();
        channel
            .get_mut()
            .write_all(&users_current.material)
            .unwrap();
    }
    frame(channel.get_mut(), &serde_json::to_vec(&plan).unwrap());
    channel.get_mut().write_all(&local.octets()).unwrap();
    channel.get_mut().write_all(&0u16.to_be_bytes()).unwrap();
    channel.get_mut().write_all(&local.octets()).unwrap();
    let certificate = pki.chain(1);
    let key = pki.key(1);
    for value in [certificate, &key] {
        channel
            .get_mut()
            .write_all(&(value.len() as u32).to_be_bytes())
            .unwrap();
    }
    channel.get_mut().write_all(certificate).unwrap();
    channel.get_mut().write_all(&key).unwrap();
    let ready = line(&mut channel);
    assert_eq!(ready["state"], "management-ready");
    let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
    let origin = format!("https://peer.ekdys.test:{}", address.port());
    let profile = serde_json::json!({
        "id":"managed","origin":origin,"address":local.to_string(),"certificate":pki.pin(1),
        "crl_sha256":pki::hash(&pki.crls),"roots":std::str::from_utf8(&pki.root).unwrap(),
        "crls":std::str::from_utf8(&pki.crls).unwrap(),"account_role":"administrator",
        "account_authority":instance,"account_deployment":deployment_id
    });
    let profile_json = profile.to_string();
    let selected_profile = client::inspect_public_profile(exe, &profile_json);
    assert_eq!(selected_profile["administrator"], true);
    let digest = selected_profile["connectionSha256"].as_str().unwrap();
    assert_eq!(
        client::check_public_profile(exe, &profile_json),
        selected_profile
    );
    let request = |mut credentials: Value, action: &Action, expected: bool| {
        credentials["profile"] = json!(profile_json);
        credentials["connectionSha256"] = json!(digest);
        credentials["user"] = json!(admin.id);
        credentials["action"] = json!(action);
        client::public_management(exe, digest, &credentials, action, expected)
    };
    let call = |password: &str, action: &Action, expected: bool| {
        request(json!({"password":password}), action, expected)
    };
    // A single authenticated operator owns the setup. Each action still goes
    // through the public CLI, including its own confirmation for mutations.
    let setup = Zeroizing::new(hex(&*random_root()));
    request(
        json!({"password":admin.password, "remember":setup.as_str()}),
        &Action::Status,
        true,
    )
    .unwrap();
    let operator =
        |action: &Action| request(json!({"resume":setup.as_str()}), action, true).unwrap();
    if matches!(scenario, Scenario::ExhaustBudget) {
        // The authenticated status request already consumed the one slot.
        let mut prior = u64::MAX;
        for action in [
            Action::Registration(registration::Change::GetPendingCount),
            Action::Logs(Default::default()),
            Action::Stop,
        ] {
            let reply = operator(&action);
            let wait = reply["retryAfterMs"].as_u64().unwrap();
            assert!((1..=prior).contains(&wait));
            assert_eq!(
                reply,
                json!({"state":"rejected","code":"management_rate_limited","retryAfterMs":wait})
            );
            prior = wait;
        }
        drop(channel);
        let (output, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
        assert!(!timed_out && (output.status.success() || output.stderr == b"peer_cancelled\n"));
        return;
    }
    let mut supply =
        |channel: &mut BufReader<UnixStream>, event: Value| match event["state"].as_str() {
            Some("current-files") => {
                (files, hash) = current_manifest(entries.clone());
                assert_eq!(event["hash"], hash);
                revision = event["revision"].as_u64().unwrap();
            }
            Some("plugin-account-key-required") => {
                chat.borrow_mut().as_mut().unwrap().activate(
                    channel,
                    &pki,
                    local,
                    &announcement_key,
                    expires,
                );
            }
            Some("registration-approval-key-required") => {
                let mail = mail.as_ref().unwrap();
                frame(channel.get_mut(), mail.keys());
                let current = mail.activate(&line(channel), &pki, expires, mail_current.take());
                let mut material = current.material.clone();
                material.extend([0, 0]);
                frame(channel.get_mut(), &material);
                mail_current = Some(current);
            }
            Some("account-directory") => {
                assert!(mail.is_some());
                chat.borrow_mut().as_mut().unwrap().account_stopped(&event);
            }
            Some("control-manifest-required") => {
                frame(channel.get_mut(), &files);
                let selected = selection(&line(channel), &hash, revision);
                let authority = if let Some(mut previous) = files_current.take() {
                    let mut authority = previous.finish();
                    authority
                        .activate(authority.state().unwrap().generation, selected, &|| Ok(()))
                        .unwrap();
                    authority
                } else {
                    Authority::initialize(&files_state.path(), selected, random_root(), &|| Ok(()))
                        .unwrap()
                };
                let current = Current::serve_until(authority, &pki, expires);
                frame(channel.get_mut(), &current.material);
                files_current = Some(current);
                authenticate_control(channel);
                if let Some(c) = chat.borrow_mut().as_mut() {
                    c.ready(channel, parent);
                }
            }
            Some("stopped") => {}
            Some(state) => panic!("unexpected deployment prompt: {state}"),
            None => panic!("invalid deployment prompt"),
        };
    let launch = |operator: &Operator<'_>,
                  restart: bool,
                  channel: &mut BufReader<UnixStream>,
                  deployment: &mut Deployment,
                  supply: &mut dyn FnMut(&mut BufReader<UnixStream>, Value)| {
        let previous = if restart {
            let state = operator(&Action::Status);
            let target = PluginTarget {
                role: PluginRole::Application,
                sha256: hex(package.sha256()),
                generation: state["generation"].as_u64().unwrap(),
            };
            Some(operator(&Action::ReviewPlugin(target))["plugin"].clone())
        } else {
            None
        };
        let started = controlled(
            channel,
            operator,
            if restart {
                Action::Restart
            } else {
                Action::Start
            },
            |channel| {
                if restart {
                    if mail.is_some() {
                        let event = line(channel);
                        assert_eq!(event["state"], "account-directory");
                        supply(channel, event);
                    }
                    let event = line(channel);
                    supply(channel, event);
                    assert_eq!(line(channel)["state"], "stopped");
                }
                if chat.borrow().is_some() {
                    let event = line(channel);
                    assert_eq!(event["state"], "plugin-account-key-required");
                    supply(channel, event);
                }
                if mail.is_some() {
                    let event = line(channel);
                    assert_eq!(event["state"], "registration-approval-key-required");
                    supply(channel, event);
                }
                let event = line(channel);
                assert_eq!(event["state"], "control-manifest-required");
                supply(channel, event);
            },
        );
        assert_eq!(started["state"], "ready");
        assert_eq!(
            controlled(channel, operator, Action::OpenStorage, open_storage)["state"],
            "completed"
        );
        let target = PluginTarget {
            role: PluginRole::Application,
            sha256: hex(package.sha256()),
            generation: started["generation"].as_u64().unwrap(),
        };
        let review = operator(&Action::ReviewPlugin(target.clone()));
        assert_eq!(review["state"], "reviewed");
        assert_eq!(
            review["plugin"]["permissions"],
            serde_json::json!(package.manifest().permissions)
        );
        if previous.as_ref().is_some_and(|p| p["enabled"] == false) {
            return;
        }
        let selected = previous.map_or_else(
            || {
                package
                    .manifest()
                    .permissions
                    .iter()
                    .map(|p| p.capability)
                    .collect::<Vec<_>>()
            },
            |p| serde_json::from_value(p["granted"].clone()).unwrap(),
        );
        let change = PluginConfiguration {
            target,
            review: review["review"].as_str().unwrap().into(),
            permissions: Some(selected.clone()),
        };
        if !restart && seconds < 120 {
            let mut stale = change.clone();
            stale.review = "0".repeat(64);
            assert_eq!(
                operator(&Action::ConfigurePlugin(stale))["code"],
                "management_plugin_changed"
            );
            let mut missing = change.clone();
            missing.permissions = Some(vec![]);
            assert_eq!(
                operator(&Action::ConfigurePlugin(missing))["code"],
                "management_plugin_selection_invalid"
            );
        }
        let receipt = controlled(
            channel,
            operator,
            Action::ConfigurePlugin(change),
            |channel| {
                for _ in &selected {
                    confirm_permission(channel, deployment, &package);
                    confirm_permission(channel, deployment, &package);
                }
            },
        );
        assert_eq!(receipt["plugins"]["application"]["state"], "enabled");
    };
    launch(&operator, false, &mut channel, &mut deployment, &mut supply);
    if chat.borrow().is_some() {
        if seconds < 120 {
            check_runtime_policy(&operator);
            use ekdys_peer::admission::{Change, Rules};
            let read = Action::NetworkPolicy(Change::Read);
            let original = operator(&read);
            let scope = original["scope"].as_str().unwrap();
            let change = |revision, rules| {
                Action::NetworkPolicy(Change::Set {
                    scope: scope.to_owned(),
                    revision,
                    rules,
                })
            };
            let block = change(
                0,
                Rules {
                    deny: vec![local.to_string().try_into().unwrap()],
                    max_connections: None,
                    max_per_ip: 2,
                    ..Default::default()
                },
            );
            let receipt = operator(&block);
            assert_eq!(receipt["revision"], 1);
            assert!(receipt["rules"]["maxConnections"].is_null());
            let profile: Value =
                serde_json::from_slice(&fs::read(parent.join("chat-login.json")).unwrap()).unwrap();
            let port: u16 = profile["origin"]
                .as_str()
                .unwrap()
                .rsplit_once(':')
                .unwrap()
                .1
                .parse()
                .unwrap();
            let mut refused = std::net::TcpStream::connect(SocketAddrV4::new(local, port)).unwrap();
            refused
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            assert_eq!(refused.read(&mut [0]).unwrap(), 0);
            assert_eq!(operator(&block)["code"], "network_policy_changed");
            assert_eq!(operator(&read), receipt);
            assert_eq!(operator(&change(1, Rules::default()))["revision"], 2);
            let chat = chat.borrow();
            let user = chat.as_ref().unwrap().users()[0];
            let details = operator(&Action::UserDetails {
                user: user.to_owned(),
            });
            assert_eq!(details["id"], user);
            assert_eq!(details["email"], manual_chat::MAILBOXES[0]);
            assert_eq!(details["connections"], json!({"count":0,"addresses":[]}));
        }
        use ekdys_peer::account::management::FileTransferPolicy;
        let read = Action::FileTransferPolicy(FileTransferPolicy::Read);
        let initial = operator(&read);
        let scope = initial["scope"].as_str().unwrap();
        assert_eq!(
            initial,
            json!({"scope":scope,"enabled":true,"revision":0,"maxBytes":"1073741824"})
        );
        let set = |revision, enabled, bytes: &str| {
            Action::FileTransferPolicy(FileTransferPolicy::Set {
                scope: scope.to_owned(),
                revision,
                enabled,
                max_bytes: bytes.to_owned(),
            })
        };
        let disabled = operator(&set(0, false, "4294967315"));
        assert_eq!(
            disabled,
            json!({"scope":scope,"enabled":false,"revision":1,"maxBytes":"4294967315"})
        );
        assert_eq!(
            operator(&set(0, true, "3"))["code"],
            "file_transfer_policy_changed"
        );
        assert_eq!(operator(&read), disabled);
        let restored = operator(&set(1, true, "1073741824"));
        assert_eq!(
            restored,
            json!({"scope":scope,"enabled":true,"revision":2,"maxBytes":"1073741824"})
        );
    }
    if mail.is_some() {
        let sender = operator(&Action::Registration(registration::Change::GetMailSender));
        assert_eq!(sender["mailbox"], mailbox);
        assert_eq!(sender["configured"], false);
    }
    // Verify the full management budget while the native clients are active.
    // Both journeys must finish before the fixture can publish readiness.
    std::thread::scope(|threads| {
        if seconds < 120 {
            threads.spawn(|| {
                for _ in 0..33 {
                    assert_eq!(operator(&Action::Status)["state"], "ready");
                }
            });
        }
        if let Some(c) = chat.borrow().as_ref() {
            let broadcast = operator(&Action::Announcement(Change::Create {
                title: "Acceptance".into(),
                text: "Synthetic account announcement".into(),
                trigger: Trigger::Immediate,
                style: Style::Toast,
                recipients: None,
                at: None,
            }));
            assert_eq!(broadcast["state"], "created");
            c.prepare_conversation(exe, &profile_json, digest, (admin.id, admin.password));
            assert_eq!(
                operator(&Action::Announcement(Change::Remove {
                    id: broadcast["id"].as_str().unwrap().into(),
                }))["state"],
                "removed"
            );
        }
    });
    let renew_interval = Duration::from_secs(840);
    let mut renew_at = Instant::now() + renew_interval;
    let status = call(admin.password, &Action::Status, true).unwrap();
    assert_eq!(status["accountMailbox"], mailbox);
    if let Some(logo) = package.logo().unwrap() {
        assert_eq!(status["packageSelection"]["application"]["hasLogo"], true);
        let target = PluginTarget {
            role: PluginRole::Application,
            sha256: hex(package.sha256()),
            generation: status["generation"].as_u64().unwrap(),
        };
        let receipt = operator(&Action::PluginLogo(target));
        assert_eq!(receipt["state"], "plugin_logo");
        assert_eq!(receipt["png"], hex(&logo));
    }

    if let Some(c) = chat.borrow().as_ref() {
        assert_eq!(
            status["packageSelection"]["accountPlugin"],
            json!({"sha256":c.client_digest(), "action":"chat"})
        );
    } else {
        assert!(status["packageSelection"].get("accountPlugin").is_none());
    }
    assert_eq!(status["state"], "ready");
    assert_eq!(
        status["plugins"]["application"]["id"],
        package.manifest().name
    );
    assert_eq!(status["plugins"]["application"]["state"], "enabled");
    assert!(status["resources"]["residentBytes"].as_u64().unwrap() > 0);
    assert!(status["resources"]["cpuBasisPoints"].is_u64());
    let policy = plugin_command(
        &package.manifest().name,
        serde_json::json!({"operation":"policy"}),
    );
    assert_eq!(operator(&policy)["status"], "read");
    assert_eq!(status["announcements"], true);
    assert_eq!(status["registrationApprovals"], true);
    assert_eq!(status["userDirectory"], true);
    use ekdys_peer::account::management::ProfileModeration;
    let profile_policy = operator(&Action::ProfileModeration(ProfileModeration::Policy));
    assert!(
        ekdys_core::encoding::parse_hex::<32>(profile_policy["scope"].as_str().unwrap()).is_some()
    );
    assert_eq!(profile_policy["avatar_review"], false);
    assert_eq!(profile_policy["nickname_filter"], true);
    assert!(
        operator(&Action::ProfileModeration(ProfileModeration::Queue {
            after: None
        }))["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let list_registration = Action::Registration(registration::Change::List { after: None });
    if seconds < 120 {
        let token = "b".repeat(64);
        assert!(
            request(
                serde_json::json!({"password":admin.password,"remember":token}),
                &Action::Status,
                true
            )
            .is_some()
        );
        let participant = hex(&*management::participant_key(&[0xbb; 32]));
        let check_participant = Action::Participant(management::Participant::Check);
        assert_eq!(
            request(json!({"resume":participant}), &check_participant, true).unwrap()["state"],
            "authenticated"
        );
        assert!(request(json!({"resume":participant}), &Action::Status, false).is_none());
        assert!(request(json!({"resume":token}), &check_participant, false).is_none());
        assert!(
            request(
                serde_json::json!({"resume":token}),
                &Action::Registration(registration::Change::Require { required: true }),
                true
            )
            .is_some()
        );
        assert!(
            request(
                serde_json::json!({"resume":token,"revoke":true}),
                &Action::Status,
                true
            )
            .is_some()
        );
        assert!(request(serde_json::json!({"resume":token}), &Action::Status, false).is_none());
        assert!(request(json!({"resume":participant}), &check_participant, false).is_none());
        assert!(call(&"0".repeat(64), &Action::Status, false).is_none());
        let users = Action::Users(ekdys_peer::account::management::UserPage {
            after: None,
            query: None,
        });
        let chat = chat.borrow();
        let mut visible_users = chat.as_ref().map_or_else(|| vec![user_id], |c| c.users());
        let user_id = visible_users[0];
        let query_mailbox = if managed_directory {
            manual_chat::MAILBOXES[0]
        } else {
            user_mailbox
        };
        visible_users.sort_unstable();
        let rows: Vec<_> = visible_users
            .into_iter()
            .map(|id| json!({"id":id,"enabled":true}))
            .collect();
        assert_eq!(
            operator(&users),
            json!({"state":"listed","next":null,"users":rows})
        );
        for (query, after, matches) in [
            (user_id[5..13].to_owned(), None, true),
            (query_mailbox.to_ascii_uppercase(), None, true),
            ("missing@example.test".into(), None, false),
            (user_id[5..13].to_owned(), Some(user_id.to_owned()), false),
        ] {
            let action = Action::Users(ekdys_peer::account::management::UserPage {
                after,
                query: Some(query),
            });
            let receipt = operator(&action);
            let expected = if matches {
                json!([{"id":user_id,"enabled":true}])
            } else {
                json!([])
            };
            assert_eq!(
                receipt,
                json!({"state":"listed","next":null,"users":expected})
            );
        }
        let registration = operator(&list_registration);
        assert_eq!(registration["required"], true);
        assert_eq!(registration["applications"], serde_json::json!([]));
        let get_template = Action::Registration(registration::Change::GetMailTemplate);
        assert!(call(&"0".repeat(64), &get_template, false).is_none());
        let default = operator(&get_template);
        assert_eq!(default["revision"], 0);
        assert_eq!(default["custom"], false);
        let template = registration::MailTemplate {
            subject: "Welcome to Ekdys".into(),
            body: "To finish registration, enter {{code}}.".into(),
        };
        let save = Action::Registration(registration::Change::SetMailTemplate {
            revision: 0,
            template: Some(template.clone()),
        });
        let saved = operator(&save);
        assert_eq!(saved["template"], json!(template));
        assert_eq!(saved["revision"], 1);
        assert_eq!(operator(&get_template), saved);
        assert_eq!(
            operator(&save)["code"],
            "registration_mail_template_changed"
        );
        let reset = Action::Registration(registration::Change::SetMailTemplate {
            revision: 1,
            template: None,
        });
        let restored = operator(&reset);
        assert_eq!(restored["template"], default["template"]);
        assert_eq!(restored["revision"], 2);
        for required in [false, true] {
            let changed = operator(&Action::Registration(registration::Change::Require {
                required,
            }));
            assert_eq!(changed["required"], required);
        }
        let action = Action::Announcement(Change::Create {
            trigger: Trigger::FirstConnection,
            at: None,
            recipients: Some(vec![user_id.into()]),
            title: "Fixture welcome".into(),
            style: Style::Toast,
            text: "Fixture welcome".into(),
        });
        let created = operator(&action);
        let listed = operator(&Action::Announcement(Change::List));
        assert_eq!(created["state"], "created");
        assert_eq!(listed["rules"][0]["id"], created["id"]);
        assert_eq!(listed["rules"][0]["recipientCount"], 1);
        let wrong = Action::Announcement(Change::Create {
            title: "Not registered".into(),
            text: "Fixture only".into(),
            trigger: Trigger::Immediate,
            style: Style::Toast,
            at: None,
            recipients: Some(vec![format!("user:{}", "f".repeat(32))]),
        });
        assert_eq!(
            call(admin.password, &wrong, true).unwrap()["code"],
            "announcement_recipient_unavailable"
        );
        assert_eq!(
            call(
                admin.password,
                &Action::Announcement(Change::Remove {
                    id: created["id"].as_str().unwrap().to_owned(),
                }),
                true
            )
            .unwrap()["state"],
            "removed"
        );
    }

    request(
        json!({"resume":setup.as_str(),"revoke":true}),
        &Action::Status,
        true,
    )
    .unwrap();
    drop(setup);
    // Never carry the preparation session into the interactive window.
    let operator = |action: &Action| call(admin.password, action, true).unwrap();

    let registration =
        RegistrationApprovals::open(&registration_path, &deployment_id, registration_key).unwrap();
    let accounts = manual_accounts::Accounts::start(
        user_owner,
        &users_current,
        &pki,
        &deployment_id,
        registration,
        expires,
        (local, additional_source),
    );
    let user_profile = serde_json::json!({
        "id":"account","origin":format!("https://peer.ekdys.test:{}", accounts.login.port()),
        "address":local.to_string(),"certificate":pki.pin(1),"crl_sha256":pki::hash(&pki.crls),
        "roots":std::str::from_utf8(&pki.root).unwrap(), "crls":std::str::from_utf8(&pki.crls).unwrap(),
        "account_authority":accounts.instance, "account_deployment":deployment_id,
        "registration_authority":accounts.instance, "registration_port":accounts.registration.port().to_string(),
    });
    let authority = instance.to_owned();
    accounts.publish_services(ekdys_peer::account::services::AdministratorService {
        selectors: [admin.id, mailbox]
            .into_iter()
            .map(|name| ekdys_peer::account::services::administrator_selector(&authority, name))
            .collect(),
        authority,
        port: address.port(),
    });
    let user_profile_path = parent.join("account-profile.json");
    write_public(&user_profile_path, &user_profile);
    let profile_path = parent.join("server-profile.json");
    write_public(&profile_path, &profile);
    let ready = serde_json::json!({
        "id":admin.id,"origin":origin,"profile":profile_path,"expiresInSeconds":
        expires.saturating_duration_since(Instant::now()).as_secs(), "accountProfile":user_profile_path,
    });
    let listener = UnixListener::bind(socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    write_public(&parent.join("ready.json"), &ready);
    let stopping = loop {
        let now = Instant::now();
        if now >= expires {
            break false;
        }
        if now >= renew_at {
            let state = operator(&Action::Status);
            if state["state"] == "ready" && state["maintenancePending"] != true {
                launch(&operator, true, &mut channel, &mut deployment, &mut supply);
            }
            renew_at += renew_interval;
        }
        let wait_ms = renew_at
            .min(expires)
            .saturating_duration_since(Instant::now())
            .as_millis()
            .saturating_add(1);
        let mut ready = [
            PollFd::new(listener.as_fd(), PollFlags::POLLIN),
            PollFd::new(channel.get_ref().as_fd(), PollFlags::POLLIN),
        ];
        match poll(&mut ready, PollTimeout::try_from(wait_ms).unwrap()) {
            Ok(0) | Err(nix::errno::Errno::EINTR) => continue,
            Ok(_) => {}
            Err(error) => panic!("local status poll: {error}"),
        }
        if ready[1]
            .revents()
            .is_some_and(|flags| flags.contains(PollFlags::POLLIN))
        {
            let mut response = String::new();
            if std::io::BufRead::read_line(&mut channel, &mut response)
                .ok()
                .filter(|size| *size > 0)
                .is_none()
            {
                drop(channel);
                let (output, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
                let code = std::str::from_utf8(&output.stderr)
                    .unwrap_or("")
                    .lines()
                    .last()
                    .filter(|line| {
                        (3..=80).contains(&line.len())
                            && line
                                .bytes()
                                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
                    })
                    .unwrap_or(if timed_out {
                        "management_exit_timeout"
                    } else {
                        "management_control_closed"
                    });
                for line in std::str::from_utf8(&output.stderr)
                    .unwrap_or("")
                    .lines()
                    .take(3)
                {
                    if let Some((stage, cause)) = line.split_once(' ')
                        && matches!(
                            stage,
                            "management_request" | "management_listener" | "management_child"
                        )
                        && (3..=80).contains(&cause.len())
                        && cause
                            .bytes()
                            .all(|ch| ch.is_ascii_lowercase() || ch == b'_')
                    {
                        eprintln!("{stage} fixture: {cause}");
                    }
                }
                panic!("management fixture: {code}");
            }
            assert!(
                response.len() < 65536,
                "management fixture: management_output_invalid"
            );
            let event: Value = serde_json::from_str(&response)
                .expect("management fixture: management_output_invalid");
            match event["state"].as_str() {
                Some("management-confirmation") => {
                    confirm_proposal(&mut channel, &mut deployment, &package, event)
                }
                Some("control-manifest-required") => {
                    supply(&mut channel, event);
                    let result =
                        controlled(&mut channel, &operator, Action::OpenStorage, open_storage);
                    assert_eq!(result["state"], "completed");
                }
                Some("storage-key-required") if event["request"].is_null() => {
                    frame(channel.get_mut(), &super::chat::STORAGE_ROOT)
                }
                _ => supply(&mut channel, event),
            }
            continue;
        }
        match listener.accept() {
            Ok((mut peer, _)) => {
                peer.set_nonblocking(true).unwrap();
                let mut ready = [PollFd::new(peer.as_fd(), PollFlags::POLLIN)];
                if !matches!(poll(&mut ready, PollTimeout::from(1000u16)), Ok(1)) {
                    continue;
                }
                let mut request = [0];
                if peer.read_exact(&mut request).is_ok() {
                    match request[0] {
                        b'q' => {
                            let _ = peer.write_all(br#"{"state":"stopping"}"#);
                            break true;
                        }
                        b'c' => {
                            let fields = Zeroizing::new(
                                serde_json::to_vec(&serde_json::json!({
                                    "id":admin.id,"mailbox":mailbox,"password":admin.password,
                                }))
                                .unwrap(),
                            );
                            let _ = peer.write_all(&fields);
                        }
                        b'u' => {
                            let fields = Zeroizing::new(
                                serde_json::to_vec(&serde_json::json!({
                                    "id":user_record["id"],"mailbox":user_mailbox,"password":user_record["password"],
                                }))
                                .unwrap(),
                            );
                            let _ = peer.write_all(&fields);
                        }
                        b'r' if seconds < 120 => {
                            let get_sender =
                                Action::Registration(registration::Change::GetMailSender);
                            let before = mail.as_ref().map(|_| operator(&get_sender));
                            launch(&operator, true, &mut channel, &mut deployment, &mut supply);
                            if let Some(before) = before {
                                assert_eq!(operator(&get_sender), before);
                            }
                            let _ = peer.write_all(br#"{"state":"restarted"}"#);
                        }
                        key @ (b'1' | b'2') => {
                            if let Some(c) = chat.borrow().as_ref() {
                                c.credentials(usize::from(key - b'1'), &mut peer);
                            }
                        }
                        b'm' => accounts.read_mail(&mut peer),
                        b'a' if seconds < 120 => {
                            let pending = call(admin.password, &list_registration, true).unwrap();
                            let rows = pending["applications"].as_array().unwrap();
                            if rows.len() == 1 {
                                let action = Action::Registration(registration::Change::Decide {
                                    id: rows[0]["id"].as_str().unwrap().to_owned(),
                                    approved: true,
                                });
                                let approved = call(admin.password, &action, true).unwrap();
                                let _ = peer.write_all(&serde_json::to_vec(&approved).unwrap());
                            }
                        }
                        _ => {}
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("local status socket: {error}"),
        }
    };
    if stopping {
        drop(channel);
    }
    let (output, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
    assert!(
        !timed_out && (output.status.success() || stopping && output.stderr == b"peer_cancelled\n"),
        "management service: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    accounts.join();
}

// The disposable deployment controller confirms only the preselected chat package
// and its three declared controls. Keep each encrypted candidate before acknowledging.
fn confirm_permission(
    channel: &mut BufReader<UnixStream>,
    deployment: &mut Deployment,
    package: &ekdys_package::Package,
) {
    let envelope = line(channel);
    confirm_proposal(channel, deployment, package, envelope);
}
fn confirm_proposal(
    channel: &mut BufReader<UnixStream>,
    deployment: &mut Deployment,
    package: &ekdys_package::Package,
    envelope: Value,
) {
    assert_eq!(envelope["state"], "management-confirmation");
    let message = envelope["message"].as_str().unwrap();
    let capability = match envelope["action"].as_str().unwrap() {
        "approve-application" | "revoke-application" => ekdys_core::Capability::AppHandle,
        "approve-storage-read" | "revoke-storage-read" => ekdys_core::Capability::StorageRead,
        "approve-storage-write" | "revoke-storage-write" => ekdys_core::Capability::StorageWrite,
        _ => panic!("unexpected fixture permission"),
    };
    let manifest = package.manifest();
    let permission = manifest
        .permissions
        .iter()
        .find(|p| p.capability == capability)
        .unwrap();
    if message.starts_with("consent ") {
        assert_eq!(
            message,
            format!(
                "consent {} {} {} 900s {:?} [yes/deny]",
                manifest.name,
                capability.as_str(),
                permission.scope,
                permission.purpose
            )
        );
        frame(channel.get_mut(), b"yes\n");
        return;
    }
    let fields = message.split_ascii_whitespace().collect::<Vec<_>>();
    let [
        "authorization_state_prepared",
        previous,
        next,
        _,
        ciphertext,
    ] = fields.as_slice()
    else {
        panic!("invalid authorization proposal");
    };
    assert_eq!(*previous, deployment.state_hash);
    let bytes = ciphertext.as_bytes();
    assert_eq!(
        hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref()),
        *next
    );
    let path = deployment.fixture.0.join(format!("review-{next}"));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
    {
        Ok(mut file) => {
            file.write_all(bytes).unwrap();
            file.sync_all().unwrap();
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            assert!(
                fs::read(&path).unwrap() == bytes,
                "authorization proposal changed"
            );
        }
        Err(error) => panic!("authorization proposal could not be stored: {error}"),
    }
    fs::File::open(&deployment.fixture.0)
        .unwrap()
        .sync_all()
        .unwrap();
    deployment.state_hash = (*next).into();
    frame(
        channel.get_mut(),
        format!("commit authorization {next}\n").as_bytes(),
    );
}

type Operator<'a> = dyn Fn(&Action) -> Value + Sync + 'a;

fn controlled(
    channel: &mut BufReader<UnixStream>,
    operator: &Operator<'_>,
    action: Action,
    supply: impl FnOnce(&mut BufReader<UnixStream>),
) -> serde_json::Value {
    std::thread::scope(|threads| {
        let remote = threads.spawn(|| operator(&action));
        supply(channel);
        remote.join().unwrap()
    })
}

fn write_public(path: &Path, value: &serde_json::Value) {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap()
        .write_all(&serde_json::to_vec_pretty(value).unwrap())
        .unwrap();
}
