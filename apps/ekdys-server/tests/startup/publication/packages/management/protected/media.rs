//! Actual CLI -> authenticated server process -> original actor/Store/worker.
use super::*;
use crate::accounts::devices::{self, remote as client};
use ekdys_core::{Capability, Consent, Host};
use ekdys_server::bootstrap::storage::{StorageReference, StorageReferencePlan};
use ekdys_storage::{Compression, Context, Limits, Store};

#[test]
#[ignore = "explicit same-source CLI/compute worker; Linux requires the qualified media runtime"]
fn actual_cli_and_service_assemble_plugin_media_without_a_second_authority() {
    let cli = PathBuf::from(std::env::var_os("EKDYS_TEST_CLI").expect("explicit CLI"));
    let worker =
        PathBuf::from(std::env::var_os("EKDYS_STORAGE_TEST_WORKER").expect("explicit worker"));
    for allowed in [false, true] {
        exercise(&cli, &worker, allowed);
    }
}

fn exercise(cli: &Path, worker: &Path, allowed: bool) {
    let fixture = StartupDirectory::new();
    let users = crate::accounts::Directory::new();
    let account = devices::fixture(&users);
    let expected = client::current::expected(&users, &account);
    let user = account["id"].as_str().unwrap();
    let pki = pki::Pki::new();
    let package_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/media-ts");
    let package = ekdys_package::Package::read(&package_path).unwrap();
    let manifest = package.manifest();
    let mut payload: serde_json::Value = serde_json::from_str(&bootstrap_payload()).unwrap();
    payload["authorization"] = serde_json::json!([{
        "id":manifest.name, "packageHash":hex(package.sha256()),
        "capabilities":manifest.permissions.iter().map(|p| p.capability).collect::<Vec<_>>()
    }]);
    payload["subjects"][0]["id"] =
        serde_json::json!(ekdys_server::subjects::account_subject(user).unwrap());
    let policy = sign_policy(&fixture, &payload.to_string());
    fixture.write("credentials.json", &policy.envelope, 0o600);
    fixture.write_checkpoint(&policy.hash);
    let reference = crate::accounts::Directory::new();
    let database = crate::accounts::Directory::new();
    let context = Context::new(
        [73; 16],
        &manifest.name,
        user,
        Limits::new(4, 262144).unwrap(),
    )
    .unwrap();
    let plan = StorageReferencePlan::new(&database.path().with_file_name("records.db"), context, 1)
        .unwrap();
    let hash = plan
        .create(&reference.path(), Zeroizing::new([31; 32]))
        .unwrap();
    let selected = StorageReference::load(&reference.path(), &hash, &manifest.name).unwrap();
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
        selected.database_path(),
        selected.unseal(Zeroizing::new([31; 32])).unwrap(),
        selected.context().clone(),
        &host,
    )
    .unwrap();
    store
        .begin_write(
            &host,
            "media:synthetic",
            None,
            include_bytes!("../../../../../../../../tests/fixtures/media/png.bin"),
            Compression::Disabled,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    store.close().unwrap();
    drop(store);
    drop(selected);
    let arguments = [
        "--plugin-media".into(),
        users.path().to_str().unwrap().into(),
        "a".repeat(64),
        account["recordHash"].as_str().unwrap().into(),
        user.into(),
        "/media-worker".into(),
        "/backend".into(),
        "acc2221ca89bd85d2084d5087542c237d4f518e4e019a4673bab007096bd15c3".into(),
        "--serve".into(),
        "--storage".into(),
        reference.path().to_str().unwrap().into(),
        hash,
        fixture.0.join("certificate.pem").to_str().unwrap().into(),
        fixture.0.join("private-key.pem").to_str().unwrap().into(),
        fixture.0.join("credentials.json").to_str().unwrap().into(),
        fixture.checkpoint_path().to_str().unwrap().into(),
        fixture.trusted_key().into(),
        policy.hash,
        worker.to_str().unwrap().into(),
        package_path.to_str().unwrap().into(),
    ];
    let mut process = Protected::spawn_files(
        env!("CARGO_BIN_EXE_ekdys-server"),
        &arguments,
        &[
            (fixture.0.join("credentials.json"), "configuration"),
            (fixture.checkpoint_path(), "checkpoint"),
            (users.path(), "user-directory"),
            (
                users.path().with_file_name("accounts.enc.attempts.enc"),
                "user-attempts",
            ),
            (reference.path(), "storage-reference"),
        ],
    );
    process.input.get_mut().write_all(&[7; 32]).unwrap();
    let offer = line(&mut process.input);
    assert_eq!(offer["currentRevision"], expected.revision);
    assert_eq!(offer["currentHash"], hex(&expected.hash));
    let state = crate::accounts::Directory::new();
    let authority = Authority::initialize(
        &state.path(),
        Selection {
            deployment: [0xaa; 32],
            instance: decode(offer["instance"].as_str().unwrap())
                .try_into()
                .unwrap(),
            revision: expected.revision,
            hash: expected.hash,
        },
        Zeroizing::new([53; 32]),
        &|| Ok(()),
    )
    .unwrap();
    let _current = Current::serve(authority, &pki);
    process
        .input
        .get_mut()
        .write_all(&_current.material)
        .unwrap();
    process
        .input
        .get_mut()
        .write_all(&[127, 0, 0, 1, 0, 0])
        .unwrap();
    process
        .input
        .get_mut()
        .write_all(&decode(&pki.pin(0)))
        .unwrap();
    process.input.get_mut().write_all(&pairing(&pki)).unwrap();
    let ready = line(&mut process.input);
    assert_eq!(ready["state"], "media-ready");
    let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
    let challenge = String::from_utf8(process.output_line()).unwrap();
    let signature = ekdys_server::authorization::control::sign_control(
        &ADMINISTRATOR_SEED,
        challenge.trim().strip_prefix("control_challenge ").unwrap(),
    )
    .unwrap();
    process
        .input
        .get_mut()
        .write_all(format!("authenticate {}\n", signature.signature).as_bytes())
        .unwrap();
    assert_eq!(
        String::from_utf8(process.output_line()).unwrap().trim(),
        "control_authenticated"
    );
    assert!(
        String::from_utf8(process.output_line())
            .unwrap()
            .starts_with("consent ")
    );
    process.input.get_mut().write_all(b"yes\n").unwrap();
    let ready = String::from_utf8(process.output_line()).unwrap();
    assert!(ready.starts_with("ready localhost:"), "{ready}");
    for command in ["approve storage read", "approve media"] {
        process
            .input
            .get_mut()
            .write_all(format!("{command}\n").as_bytes())
            .unwrap();
        assert!(
            String::from_utf8(process.output_line())
                .unwrap()
                .starts_with("consent ")
        );
        process.input.get_mut().write_all(b"yes\n").unwrap();
        assert_eq!(
            String::from_utf8(process.output_line()).unwrap().trim(),
            "control_ok"
        );
    }
    if !allowed {
        process
            .input
            .get_mut()
            .write_all(b"revoke media\n")
            .unwrap();
        assert_eq!(
            String::from_utf8(process.output_line()).unwrap().trim(),
            "control_ok"
        );
    }
    process
        .input
        .get_mut()
        .write_all(b"open storage\n")
        .unwrap();
    assert_eq!(
        String::from_utf8(process.output_line()).unwrap().trim(),
        "storage_root_required"
    );
    process.input.get_mut().write_all(&[31; 32]).unwrap();
    assert_eq!(
        String::from_utf8(process.output_line()).unwrap().trim(),
        "control_ok"
    );
    let registry = crate::accounts::Directory::new();
    let initial = client::change(cli, &registry.path(), None, None);
    let hash = client::change(
        cli,
        &registry.path(),
        Some(&initial),
        Some(serde_json::json!({
            "operation":"add", "id":"media", "origin":format!("https://peer.ekdys.test:{}", address.port()),
            "address":"127.0.0.1", "certificate":pki.pin(1), "crl_sha256":pki::hash(&pki.crls),
            "roots":std::str::from_utf8(&pki.root).unwrap(), "crls":std::str::from_utf8(&pki.crls).unwrap()
        })),
    );
    let hash = client::change(
        cli,
        &registry.path(),
        Some(&hash),
        Some(serde_json::json!({"operation":"default", "server":"media"})),
    );
    let (child, mut channel) =
        client::cli_start(cli, &registry.path(), "preview-media", Some(&hash));
    let client_package =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/peer-ts");
    client::send(
        &mut channel,
        &serde_json::json!({
            "account":{"package":client_package, "instance":"main", "authority":offer["instance"], "deployment":"a".repeat(64),
                "user":user, "password":account["password"], "chain":std::str::from_utf8(pki.chain(0)).unwrap(), "key":std::str::from_utf8(&pki.key(0)).unwrap()},
            "preview":{"kind":"plugin", "request":serde_json::json!({"version":1,"kind":"data","id":1,"revision":1,"inputRevision":1,"action":"preview",
                "value":serde_json::json!({"revision":"1","profile":"rgba"}).to_string()}).to_string()}
        }),
    );
    process
        .input
        .get_mut()
        .write_all(b"preview media\n")
        .unwrap();
    let response = client::receive_bytes(&mut channel, 2);
    let rejected = !allowed || !cfg!(target_os = "linux");
    let output = client::end(child, !rejected);
    let response = response.unwrap_or_else(|error| {
        panic!(
            "media reply: {error}; CLI: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    if rejected {
        let expected = if allowed {
            "media_platform_unqualified"
        } else {
            "permission_denied"
        };
        assert!(
            response
                .windows(expected.len())
                .any(|value| value == expected.as_bytes())
        );
        assert_eq!(output.stderr, b"server_media_rejected\n");
        assert_eq!(
            String::from_utf8(process.output_line()).unwrap().trim(),
            format!("control_rejected {expected}")
        );
    } else {
        assert_eq!(response[0], 1);
        let selection_bytes = usize::from(response[1]);
        let selection =
            ekdys_peer::account::media::Request::parse(&response[2..2 + selection_bytes]).unwrap();
        assert_eq!(selection.record(), "media:synthetic");
        assert_eq!(selection.revision(), 1);
        assert!(selection.profile() == ekdys_peer::account::media::Profile::Rgba);
        assert_eq!(
            &response[2 + selection_bytes..],
            fs::read("/expected/png.bin").unwrap()
        );
        assert_eq!(
            String::from_utf8(process.output_line()).unwrap().trim(),
            "control_ok"
        );
    }
    process
        .input
        .get_mut()
        .write_all(b"status\nquit\n")
        .unwrap();
    let status: serde_json::Value = serde_json::from_slice(&process.output_line()).unwrap();
    assert_eq!(status["application"]["state"], "enabled");
    process.input.get_mut().shutdown(Shutdown::Write).unwrap();
    let (output, timed_out) = process.child.finish(Duration::from_secs(10)).unwrap();
    assert!(!timed_out && output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
}
