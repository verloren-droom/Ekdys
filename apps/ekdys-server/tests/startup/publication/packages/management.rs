//! Real supervisor -> real service process -> original actor/current owners.
use super::*;
use crate::accounts::devices::remote as client;
use ekdys_peer::{
    Control, Listener, Service,
    account::{
        management::{self, Action},
        password::UserSelection,
    },
    current::Selection,
};
use ekdys_server::{
    accounts::{AccountKey, AdministratorPlan, RecoveryKey},
    current::Authority,
};
use std::{
    io::{BufRead, BufReader},
    net::{Ipv4Addr, SocketAddrV4},
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::{Arc, atomic::AtomicBool},
    thread::JoinHandle,
};

#[cfg(feature = "sqlcipher")]
#[path = "../../../../../../plugins/chat-ts/test/rust/supervised/chat.rs"]
mod chat;
#[cfg(feature = "sqlcipher")]
#[path = "../../../../../../plugins/chat-ts/test/rust/supervised/manual.rs"]
mod manual;

#[cfg(feature = "sqlcipher")]
fn random_root() -> Zeroizing<[u8; 32]> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(&mut *key).unwrap();
    key
}

struct Current {
    stop: Arc<AtomicBool>,
    task: Option<JoinHandle<Authority>>,
    material: Zeroizing<Vec<u8>>,
}
impl Current {
    fn serve(owner: Authority, pki: &pki::Pki) -> Self {
        Self::serve_until(owner, pki, Instant::now() + Duration::from_secs(60))
    }

    fn serve_until(mut owner: Authority, pki: &pki::Pki, deadline: Instant) -> Self {
        let listener = Listener::bind(
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            &Control::new(Instant::now(), &|| false),
        )
        .unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let pair = pki.pair(2, 1, ekdys_peer::current::SCOPE);
        let material = current_input(address, pki);
        let task = std::thread::spawn(move || {
            let stopped = || cancelled.load(Ordering::Acquire);
            let mut service = Service::deployment(
                listener,
                pair,
                deadline,
                &stopped,
                Service::MAX_LOCAL_CURRENT_ACCEPTED,
            )
            .unwrap();
            while !stopped() {
                let outcome = service.respond_next(1024, |bytes, control| {
                    owner.respond(bytes, &|| control.check_release())
                });
                if stopped()
                    || (Instant::now() >= deadline && outcome == Err("peer_deadline_exceeded"))
                {
                    break;
                }
                outcome.unwrap();
            }
            service.close().unwrap();
            owner
        });
        Self {
            stop,
            task: Some(task),
            material,
        }
    }
    fn finish(&mut self) -> Authority {
        self.stop.store(true, Ordering::Release);
        self.task.take().unwrap().join().unwrap()
    }
}
impl Drop for Current {
    fn drop(&mut self) {
        if self.task.is_some() {
            let owner = self.finish();
            owner.close().unwrap();
        }
    }
}
fn pairing(pki: &pki::Pki) -> Zeroizing<Vec<u8>> {
    let key = pki.key(1);
    let fields = [&pki.root[..], &pki.crls, pki.chain(1), &*key];
    let mut bytes = Zeroizing::new(Vec::new());
    for field in fields {
        bytes.extend((field.len() as u32).to_be_bytes());
    }
    for field in fields {
        bytes.extend(field);
    }
    bytes.extend(decode(&pki::hash(&pki.crls)));
    bytes
}
fn decode(value: &str) -> Vec<u8> {
    ekdys_core::encoding::parse_hex::<32>(value)
        .unwrap()
        .to_vec()
}
fn current_input(address: SocketAddrV4, pki: &pki::Pki) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(address.ip().octets().to_vec());
    bytes.extend(address.port().to_be_bytes());
    bytes.extend(decode(&pki.pin(2)));
    let name = b"peer.ekdys.test";
    bytes.extend((name.len() as u16).to_be_bytes());
    bytes.extend(name);
    bytes.extend_from_slice(&pairing(pki));
    bytes
}
#[track_caller]
fn line(input: &mut BufReader<UnixStream>) -> serde_json::Value {
    read_line(input).expect("missing management response")
}

fn read_line(input: &mut BufReader<UnixStream>) -> Option<serde_json::Value> {
    let mut bytes = String::new();
    if input.read_line(&mut bytes).unwrap() == 0 {
        return None;
    }
    assert!(bytes.len() < 65536, "oversized management response");
    Some(serde_json::from_str(&bytes).unwrap())
}
fn frame(input: &mut UnixStream, bytes: &[u8]) {
    input
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .unwrap();
    input.write_all(bytes).unwrap();
}
fn record_manifest(deployment: &Deployment) -> (Vec<u8>, String) {
    current_manifest([
        (
            deployment.fixture.0.join("credentials.json"),
            "configuration",
        ),
        (deployment.fixture.checkpoint_path(), "checkpoint"),
        (deployment.state.clone(), "authorization-state"),
    ])
}
fn current_manifest(
    entries: impl IntoIterator<Item = (PathBuf, &'static str)>,
) -> (Vec<u8>, String) {
    let mut files = vec![];
    for (path, role) in entries {
        // The fixture controller created and independently retained these files.
        let path = fs::canonicalize(path).unwrap();
        files.push(serde_json::json!({"path":path,"role":role,"hash":hex(ring::digest::digest(&ring::digest::SHA256,&fs::read(&path).unwrap()).as_ref())}));
    }
    files.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    // Field order is the protocol's typed Manifest order.
    let body = format!(
        "{{\"version\":1,\"files\":[{}]}}",
        files
            .iter()
            .map(|value| format!(
                "{{\"path\":{},\"role\":{},\"hash\":{}}}",
                value["path"], value["role"], value["hash"]
            ))
            .collect::<Vec<_>>()
            .join(",")
    )
    .into_bytes();
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    context.update(b"Ekdys deployment control files\0\x01");
    context.update(&body);
    (body, hex(context.finish().as_ref()))
}
fn cli_management(
    cli: &Path,
    configuration: &(PathBuf, String),
    request: serde_json::Value,
    action: &Action,
    rollback: bool,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let (path, hash) = configuration;
    let (child, mut channel) = client::cli_start(cli, path, "manage", Some(hash));
    client::send(&mut channel, &request);
    if action.changes_state() {
        let confirmation = match client::receive(&mut channel, 1) {
            Ok(confirmation) => confirmation,
            Err(error) => {
                let output = client::end(child, false);
                panic!(
                    "management confirmation: {error}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        };
        assert_eq!(
            confirmation["action"],
            serde_json::to_value(action).unwrap()
        );
        client::send(
            &mut channel,
            &serde_json::json!({"confirmation":confirmation["confirmation"]}),
        );
    }
    let response = client::receive(&mut channel, 2);
    let output = client::end(child, !rollback);
    if rollback {
        assert!(response.is_err());
        assert_eq!(output.stderr, b"peer_management_unknown\n");
        return Err("peer_management_unknown");
    }
    Ok(Zeroizing::new(
        serde_json::to_vec(&response.unwrap()).unwrap(),
    ))
}
fn selection(offer: &serde_json::Value, hash: &str, revision: u64) -> Selection {
    assert_eq!(offer["currentHash"], hash);
    assert_eq!(offer["revision"], revision);
    Selection {
        deployment: [0xaa; 32],
        instance: decode(offer["instance"].as_str().unwrap())
            .try_into()
            .unwrap(),
        revision,
        hash: decode(hash).try_into().unwrap(),
    }
}
fn initialize_administrator(
    directory: &crate::accounts::Directory,
    root: &[u8; 32],
) -> Zeroizing<Vec<u8>> {
    let signer = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap();
    use ring::signature::KeyPair;
    let public = hex(signer.public_key().as_ref());
    let mut message = b"Ekdys administrator recovery enrollment\0\x01".to_vec();
    message.extend([0xaa; 32]);
    message.extend(signer.public_key().as_ref());
    let proof: [u8; 64] = signer.sign(&message).as_ref().try_into().unwrap();
    let initialized = AdministratorPlan::new(&"a".repeat(64), None)
        .unwrap()
        .initialize(
            &directory.path(),
            AccountKey::new(Zeroizing::new(*root)).unwrap(),
            RecoveryKey::new(&public).unwrap(),
            &proof,
            &|| Ok(()),
        )
        .unwrap();
    let mut secret = Zeroizing::new(Vec::new());
    initialized.deliver(&mut *secret).unwrap();
    secret
}

fn service_plan(deployment: &Deployment, revision: u64, hash: &str, seconds: u16) -> Vec<String> {
    let mut serve = vec![
        "--current-files".to_owned(),
        "a".repeat(64),
        revision.to_string(),
        hash.to_owned(),
        seconds.to_string(),
        "--serve".into(),
        "--authorization-state".into(),
        deployment.state.to_str().unwrap().into(),
        deployment.state_hash.clone(),
    ];
    serve.extend([
        deployment
            .fixture
            .0
            .join("certificate.pem")
            .to_str()
            .unwrap()
            .into(),
        deployment
            .fixture
            .0
            .join("private-key.pem")
            .to_str()
            .unwrap()
            .into(),
        deployment
            .fixture
            .0
            .join("credentials.json")
            .to_str()
            .unwrap()
            .into(),
        deployment
            .fixture
            .checkpoint_path()
            .to_str()
            .unwrap()
            .into(),
        deployment.fixture.trusted_key().into(),
        deployment.original.hash.clone(),
        deployment.fixture.0.join("worker").to_str().unwrap().into(),
        deployment
            .fixture
            .0
            .join("application")
            .to_str()
            .unwrap()
            .into(),
    ]);
    serve
}

#[test]
fn remote_management_supervises_publication_permissions_restart_and_rejects_stale_control_files() {
    exercise_management(None);
}
#[test]
#[ignore = "requires same-source EKDYS_TEST_CLI; actual CLI, supervisor, server and independent state"]
fn actual_cli_and_server_complete_management_publication_permissions_restart_and_unknown() {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    assert!(cli.is_absolute() && cli.is_file());
    exercise_management(Some(&cli));
}
fn exercise_management(cli: Option<&Path>) {
    let mut deployment = Deployment::new();
    let pki = pki::Pki::new();
    let administrator = crate::accounts::Directory::new();
    let admin_state = crate::accounts::Directory::new();
    let files_state = crate::accounts::Directory::new();
    let secret = initialize_administrator(&administrator, &[13; 32]);
    let admin: serde_json::Value = serde_json::from_slice(&secret).unwrap();
    let (mut manifest, mut hash) = record_manifest(&deployment);
    let mut revision = 1;
    let candidate = deployment.candidate();
    let mut empty_policy = deployment.payload.clone();
    empty_policy["authorization"] = serde_json::json!([]);
    let removal = sign_policy(&deployment.fixture, &empty_policy.to_string());
    let mut serve = service_plan(&deployment, revision, &hash, 60);
    let mut plan = serde_json::json!({"serve":serve,"publication":null});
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
            "28",
            "60",
            "--log-pages",
            "2",
        ])
        .stdin(Stdio::from(OwnedFd::from(input)));
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    channel.get_mut().write_all(&[13; 32]).unwrap();
    let offer = line(&mut channel);
    let admin_selection = selection(&offer, admin["recordHash"].as_str().unwrap(), 1);
    let admin_authority = Authority::initialize(
        &admin_state.path(),
        admin_selection,
        Zeroizing::new([51; 32]),
        &|| Ok(()),
    )
    .unwrap();
    let admin_current = Current::serve(admin_authority, &pki);
    channel
        .get_mut()
        .write_all(&admin_current.material)
        .unwrap();
    frame(channel.get_mut(), &serde_json::to_vec(&plan).unwrap());
    channel.get_mut().write_all(&[127, 0, 0, 1, 0, 0]).unwrap();
    channel.get_mut().write_all(&decode(&pki.pin(0))).unwrap();
    channel.get_mut().write_all(&[127, 0, 0, 1]).unwrap();
    channel.get_mut().write_all(&pairing(&pki)).unwrap();
    let ready = line(&mut channel);
    assert_eq!(ready["state"], "management-ready");
    let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
    let selected = UserSelection::new(
        offer["instance"].as_str().unwrap(),
        &"a".repeat(64),
        admin["id"].as_str().unwrap(),
    )
    .unwrap();
    let configuration = cli.map(|cli| {
        let directory = administrator.path().with_file_name("client");
        fs::DirBuilder::new().mode(0o700).create(&directory).unwrap();
        let path = directory.join("servers.enc");
        let initial = client::change(cli, &path, None, None);
        let hash = client::change(cli, &path, Some(&initial), Some(serde_json::json!({
            "operation":"add", "id":"managed", "origin":format!("https://peer.ekdys.test:{}", address.port()),
            "address":"127.0.0.1", "certificate":pki.pin(1), "crl_sha256":pki::hash(&pki.crls),
            "roots":std::str::from_utf8(&pki.root).unwrap(), "crls":std::str::from_utf8(&pki.crls).unwrap()
        })));
        (path, hash)
    });
    let mut current: Option<Current> = None;
    let mut offline_authority = None;
    let mut generation = 0;
    let mut publication = [0; 32];
    let mut log_revision = None;
    let mut review = String::new();
    let rejected_start = management::LogFilter {
        level: Some(management::LogLevel::Warn),
        query: "management_application_missing".into(),
        ..Default::default()
    };
    for (step, mut action) in [
        Action::Start,
        Action::Status,
        Action::ApproveApplication,
        Action::RevokeApplication,
        Action::Stop,
        Action::SelectPlan([0; 32]),
        Action::Status,
        Action::PublishPackages([15; 32]),
        Action::PublishPackages([0; 32]),
        Action::SelectPlan([0; 32]),
        Action::Start,
        Action::Status,
        Action::Restart,
        Action::Status,
        Action::Start,
        Action::Status,
        Action::SelectPlan([0; 32]),
        Action::Status,
        Action::PublishPackages([0; 32]),
        Action::Status,
        Action::Start,
        Action::SelectPlan([0; 32]),
        Action::Logs(Default::default()),
        Action::Logs(Default::default()),
        Action::ReviewLogCleanup(rejected_start.clone()),
        Action::ClearLogs(management::LogCleanup {
            filter: rejected_start,
            review: String::new(),
        }),
        Action::Logs(Default::default()),
        Action::Start,
    ]
    .into_iter()
    .enumerate()
    {
        if matches!(action, Action::SelectPlan(_)) {
            (manifest, hash) = record_manifest(&deployment);
            serve[2] = revision.to_string();
            serve[3] = hash.clone();
            serve[8] = deployment.state_hash.clone();
            if step == 9 {
                serve[14] = candidate.hash.clone();
                serve.push(
                    deployment
                        .fixture
                        .0
                        .join("extension")
                        .to_str()
                        .unwrap()
                        .into(),
                );
            }
            plan = serde_json::json!({"serve":serve,"publication":null});
            if step == 5 {
                let command = deployment.command(
                    "--publish-packages",
                    &candidate,
                    &deployment.fixture.0.join("application"),
                    Some(&deployment.fixture.0.join("extension")),
                );
                let mut args = serve[..5].to_vec();
                args.extend(command.get_args().map(|v| v.to_str().unwrap().to_owned()));
                let mut successor = serve.clone();
                successor[14] = candidate.hash.clone();
                successor.push(
                    deployment
                        .fixture
                        .0
                        .join("extension")
                        .to_str()
                        .unwrap()
                        .into(),
                );
                // The successor requires another explicit plan selection after
                // the independently tracked publication receipt is verified.
                plan["publication"] = serde_json::json!({"arguments":args,"serve":successor});
            } else if step == 16 {
                let mut args = serve[..5].to_vec();
                args.extend([
                    "--publish-packages".into(),
                    deployment
                        .fixture
                        .0
                        .join("credentials.json")
                        .to_str()
                        .unwrap()
                        .into(),
                    deployment
                        .fixture
                        .checkpoint_path()
                        .to_str()
                        .unwrap()
                        .into(),
                    deployment.fixture.trusted_key().into(),
                    candidate.hash.clone(),
                    removal.hash.clone(),
                    "--authorization-state".into(),
                    deployment.state.to_str().unwrap().into(),
                    deployment.state_hash.clone(),
                ]);
                plan["publication"] = serde_json::json!({"arguments":args,"serve":null});
            }
            action = Action::SelectPlan(management::plan_hash(&serde_json::to_vec(&plan).unwrap()));
        } else if matches!(step, 8 | 18) {
            action = Action::PublishPackages(publication);
        }
        match &mut action {
            Action::Logs(request) => request.revision = log_revision,
            Action::ClearLogs(cleanup) => cleanup.review = std::mem::take(&mut review),
            _ => {}
        }
        let rollback = step == 27;
        if step == 13 {
            // Lose only the application authority. The administrator retains
            // a separate live authority and must be able to start a new generation.
            offline_authority = Some(current.take().unwrap().finish());
        }
        if rollback {
            deployment
                .fixture
                .write("credentials.json", b"old-or-damaged-ciphertext", 0o600);
        }
        let result = std::thread::scope(|threads| {
            let remote = threads.spawn(|| {
                if let (Some(cli), Some(configuration)) = (cli, &configuration) {
                    return cli_management(cli, configuration, serde_json::json!({
                        "server":"managed", "authority":offer["instance"], "deployment":"a".repeat(64),
                        "user":admin["id"], "action":action, "password":admin["password"],
                        "chain":std::str::from_utf8(pki.chain(0)).unwrap(), "key":std::str::from_utf8(&pki.key(0)).unwrap()
                    }), &action, rollback);
                }
                let request = management::Request::new(action.clone()).unwrap();
                let confirmation = management::Confirmation::default();
                let outcome = pki.pair(0, 1, management::SCOPE).converse(
                    address,
                    "peer.ekdys.test",
                    &Control::new(Instant::now(), &|| false),
                    |conversation| {
                        management::execute(
                            conversation,
                            &selected,
                            Zeroizing::new(admin["password"].as_str().unwrap().to_owned()),
                            &request,
                            |hash| Ok(*hash),
                            &confirmation,
                        )
                    },
                );
                confirmation.result(outcome)
            });
            if matches!(action, Action::Stop | Action::Restart) || step == 18 {
                assert_eq!(line(&mut channel)["state"], "current-files");
                assert_eq!(line(&mut channel)["state"], "stopped");
            }
            if matches!(action, Action::SelectPlan(_)) {
                assert_eq!(line(&mut channel)["state"], "plan-required");
                frame(channel.get_mut(), &serde_json::to_vec(&plan).unwrap());
            }
            if matches!(
                action,
                Action::ApproveApplication | Action::RevokeApplication
            ) {
                if action == Action::ApproveApplication {
                    let consent = line(&mut channel);
                    assert!(consent["message"].as_str().unwrap().starts_with("consent "));
                    frame(channel.get_mut(), b"yes\n");
                }
                let proposal = line(&mut channel);
                let fields: Vec<_> = proposal["message"]
                    .as_str()
                    .unwrap()
                    .split_whitespace()
                    .collect();
                assert_eq!(fields[0], "authorization_state_prepared");
                assert_eq!(fields[1], deployment.state_hash);
                deployment.state_hash = fields[2].to_owned();
                frame(
                    channel.get_mut(),
                    format!("commit authorization {}\n", fields[2]).as_bytes(),
                );
                revision += 1;
            }
            if (matches!(action, Action::Start | Action::Restart) && step != 20)
                || matches!(step, 8 | 18)
            {
                assert_eq!(line(&mut channel)["state"], "control-manifest-required");
                frame(channel.get_mut(), &manifest);
                let activation = line(&mut channel);
                let next = selection(&activation, &hash, revision);
                let previous = offline_authority
                    .take()
                    .or_else(|| current.take().map(|mut old| old.finish()));
                let authority = if let Some(mut authority) = previous {
                    authority
                        .activate(authority.state().unwrap().generation, next, &|| Ok(()))
                        .unwrap();
                    authority
                } else {
                    Authority::initialize(
                        &files_state.path(),
                        next,
                        Zeroizing::new([52; 32]),
                        &|| Ok(()),
                    )
                    .unwrap()
                };
                let server = Current::serve(authority, &pki);
                frame(channel.get_mut(), &server.material);
                current = Some(server);
                if matches!(step, 8 | 18) {
                    let proposed = if step == 8 { &candidate } else { &removal };
                    assert_eq!(line(&mut channel)["state"], "publication-input-required");
                    let mut input = Zeroizing::new(KEY.to_vec());
                    input.extend_from_slice(&proposed.envelope);
                    frame(channel.get_mut(), &input);
                    let receipt = line(&mut channel);
                    assert_eq!(receipt["state"], "current-files");
                    revision += 3; // pending checkpoint, selected configuration, ready checkpoint
                    assert_eq!(receipt["revision"], revision);
                    assert_eq!(
                        fs::read(deployment.fixture.0.join("credentials.json")).unwrap(),
                        proposed.envelope
                    );
                    (manifest, hash) = record_manifest(&deployment);
                    assert_eq!(receipt["hash"], hash);
                } else if !rollback {
                    let prompt = line(&mut channel);
                    assert_eq!(prompt["message"], "authorization_key_required");
                    frame(channel.get_mut(), &KEY);
                    let Some(challenge) = read_line(&mut channel) else {
                        let result = remote.join().unwrap();
                        panic!(
                            "management step {step} closed before its challenge ({:?})",
                            result.err()
                        );
                    };
                    let challenge = challenge["message"]
                        .as_str()
                        .unwrap()
                        .strip_prefix("control_challenge ")
                        .unwrap();
                    let signature = ekdys_server::authorization::control::sign_control(
                        &ADMINISTRATOR_SEED,
                        challenge,
                    )
                    .unwrap();
                    frame(
                        channel.get_mut(),
                        format!("authenticate {}\n", signature.signature).as_bytes(),
                    );
                    assert_eq!(line(&mut channel)["message"], "control_authenticated");
                    generation += 1;
                }
            }
            remote.join().unwrap()
        });
        if rollback {
            assert_eq!(result.err(), Some("peer_management_unknown"));
        } else {
            let value: serde_json::Value = serde_json::from_slice(&result.unwrap()).unwrap();
            if matches!(step, 5 | 16) {
                publication = decode(value["publication"].as_str().unwrap())
                    .try_into()
                    .unwrap();
            }
            if step == 6 {
                assert_eq!(value["state"], "stopped");
                assert!(value["packageSelection"]["extension"].is_null());
                assert_eq!(
                    value["packageSelection"]["application"],
                    value["packageTarget"]["application"]
                );
                assert!(
                    value["packageTarget"]["extension"]["sha256"]
                        .as_str()
                        .is_some()
                );
                assert_eq!(
                    value["packagePublication"],
                    ekdys_core::encoding::encode_hex(&publication)
                );
            }
            if step == 7 {
                assert_eq!(
                    value,
                    serde_json::json!({"state":"rejected","code":"management_plan_mismatch"})
                );
            }
            if step == 8 {
                assert_eq!(value["state"], "published");
                assert_eq!(value["configurationHash"], candidate.hash);
            }
            if action == Action::Status && value["state"] == "ready" {
                assert_eq!(
                    value["plugins"]["application"]["call_error"], "plugin_disabled",
                    "step {step}: {value}"
                );
            }
            if step == 13 {
                assert_eq!(value["state"], "stopped");
                assert_eq!(value["generation"], generation);
                assert_eq!(value["serviceFailure"], "current_unavailable");
                assert!(value["resources"].is_null());
            }
            if step == 14 {
                assert_eq!(value["state"], "ready");
                assert_eq!(value["generation"], generation);
                assert!(value.get("serviceFailure").is_none());
            }
            if step == 15 {
                assert_eq!(value["state"], "ready");
                assert!(value.get("packagePublication").is_none());
            }
            if step == 17 {
                assert_eq!(value["state"], "ready");
                assert!(
                    value["packageSelection"]["extension"]["sha256"]
                        .as_str()
                        .is_some()
                );
                assert_eq!(
                    value["packageTarget"],
                    serde_json::json!({"application":null,"extension":null})
                );
            }
            if step == 18 {
                assert_eq!(
                    value,
                    serde_json::json!({"state":"published","configurationHash":removal.hash})
                );
            }
            if step == 19 {
                assert_eq!(
                    value["packageSelection"],
                    serde_json::json!({"application":null,"extension":null})
                );
                assert!(value.get("packageTarget").is_none());
            }
            if step == 22 {
                assert_eq!(value["state"], "logs");
                assert_eq!(value["pollAfterMs"], serde_json::Value::Null);
                log_revision = Some(value["revision"].as_u64().unwrap());
                let rows = value["entries"].as_array().unwrap();
                assert!(rows.len() > 8);
                assert!(
                    rows.iter()
                        .any(|row| row["code"] == "management_application_missing")
                );
                assert!(rows.iter().all(|row| row["action"] != "status"));
            }
            if step == 23 {
                assert_eq!(value, serde_json::json!({"state":"logs-current"}));
            }
            if step == 24 {
                assert_eq!(value["state"], "log-cleanup-review");
                assert_eq!(value["count"], 1);
                review = value["review"].as_str().unwrap().into();
            }
            if step == 25 {
                assert_eq!(
                    value,
                    serde_json::json!({"state":"logs-cleared","removed":1})
                );
            }
            if step == 26 {
                assert_eq!(value["state"], "logs");
                let rows = value["entries"].as_array().unwrap();
                assert_eq!(rows[0]["action"], "clear-logs");
                assert!(
                    rows.iter()
                        .all(|row| row["code"] != "management_application_missing")
                );
                assert_ne!(value["revision"].as_u64(), log_revision);
            }
            if step == 20 {
                assert_eq!(
                    value,
                    serde_json::json!({"state":"rejected","code":"management_application_missing"})
                );
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if value["state"] == "ready" && matches!(action, Action::Status | Action::Restart) {
                assert!(value["resources"]["residentBytes"].as_u64().unwrap_or(0) > 0);
                assert!(value["resources"]["cpuBasisPoints"].is_u64());
            }
        }
    }
    drop(channel);
    let (out, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
    assert!(!timed_out);
    assert!(!out.status.success());
    assert!(
        !deployment.fixture.0.join("worker-started").exists(),
        "restart must not restore prior grants"
    );
}

#[path = "management/protected.rs"]
mod protected;
