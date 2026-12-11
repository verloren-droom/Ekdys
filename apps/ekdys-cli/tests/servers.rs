#![cfg(unix)]
//! Actual CLI processes, private persistence and synthetic authenticated HTTPS.
#[path = "servers/email.rs"]
mod email;
#[path = "servers/file_transfer.rs"]
mod file_transfer;
#[path = "servers/management.rs"]
mod management;
#[path = "../../../tests/support/peer_pki.rs"]
mod pki;
#[path = "servers/plugins.rs"]
mod plugins;
use ekdys_cli::server_channel::LocalCipher;
use ekdys_cli::servers::{Change, Control, Registry, RegistryKey, ServerProfile};
use ekdys_core::encoding::parse_hex;
use ekdys_package::Package;
use pki::{Pki, hash};
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    net::TcpListener,
    os::{
        fd::{AsFd, OwnedFd},
        unix::{fs::PermissionsExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
const PROFILE: &str = "1111111111111111111111111111111111111111111111111111111111111111";
struct Process(Option<Child>);
impl Drop for Process {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
struct Directory(PathBuf);
impl Directory {
    fn new(pki: &Pki) -> Self {
        let path = pki.record_path("server-config");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
    fn file(&self) -> PathBuf {
        self.0.join("servers")
    }
}
fn package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/peer-ts")
}
fn cli(
    path: &Path,
    op: &str,
    expected: Option<&str>,
    fields: &[&str],
    material: Option<(&[u8], &[u8])>,
) -> Result<serde_json::Value, String> {
    let request = match op {
        "add" | "replace" => {
            let (roots, crls) = material.unwrap();
            Some(
                serde_json::json!({"operation":op,"id":fields[0],"origin":fields[1],"address":fields[2],"certificate":fields[3],"crl_sha256":fields[4],"roots":std::str::from_utf8(roots).unwrap(),"crls":std::str::from_utf8(crls).unwrap()}),
            )
        }
        "default" => Some(
            serde_json::json!({"operation":"default","server":if fields[0]=="-"{None}else{Some(fields[0])}}),
        ),
        "bind" => Some(
            serde_json::json!({"operation":"bind","package":fields[0],"instance":fields[1],"server":fields[2]}),
        ),
        "unbind" => Some(serde_json::json!({"operation":"unbind","instance":fields[0]})),
        "remove" => Some(serde_json::json!({"operation":"remove","server":fields[0]})),
        "probe" => {
            Some(serde_json::json!({"operation":"probe","package":fields[0],"instance":fields[1]}))
        }
        _ => None,
    };
    let request = request.map(|r| serde_json::to_vec(&r).unwrap());
    cli_request(
        path,
        if matches!(op, "init" | "show" | "probe") {
            op
        } else {
            "change"
        },
        expected,
        request.as_deref(),
    )
}
fn cli_request(
    path: &Path,
    op: &str,
    expected: Option<&str>,
    request: Option<&[u8]>,
) -> Result<serde_json::Value, String> {
    let (mut channel, input) = UnixStream::pair().unwrap();
    channel
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    channel
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"));
    command.args(["server", op]);
    if !matches!(op, "inspect-connection" | "check-connection") {
        command.arg(path);
    }
    command.arg(PROFILE);
    if let Some(expected) = expected {
        command.arg(expected);
    }

    let mut process = Process(Some(
        command
            .stdin(Stdio::from(OwnedFd::from(input)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    ));
    // Command retains its Stdio specification for a possible later spawn.
    // Release that parent copy so a child refusal produces real channel EOF.
    drop(command);
    let cipher = LocalCipher::new(Zeroizing::new([9; 32]), PROFILE).unwrap();
    let mut input = Zeroizing::new(vec![9; 32]);
    if let Some(request) = request {
        let body = cipher.seal(0, Zeroizing::new(request.to_vec())).unwrap();
        input.extend_from_slice(&(body.len() as u32).to_be_bytes());
        input.extend_from_slice(&body);
    }
    channel.write_all(&input).unwrap();
    drop(input);
    let result = loop {
        let mut header = [0; 5];
        match channel.read(&mut header[..1]) {
            Ok(0) => break None,
            Ok(_) => channel.read_exact(&mut header[1..]).unwrap(),
            // Linux can reset the socket when a refusing child closes it with
            // unread input. Only the exit status and diagnostic confirm refusal.
            Err(error) if error.kind() == ErrorKind::ConnectionReset => break None,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => panic!("private channel op={op}: {error}"),
        }
        let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        assert!(length <= 65536);
        let mut bytes = vec![0; length];
        channel.read_exact(&mut bytes).unwrap();
        let plaintext = cipher.open(header[0], &bytes).unwrap();
        assert!(!bytes.windows(7).any(|b| b == b"https://"));
        let value: serde_json::Value = serde_json::from_slice(&plaintext).unwrap();
        match header[0] {
            1 => {
                let confirm = parse_hex::<32>(value["sha256"].as_str().unwrap()).unwrap();
                channel.write_all(&confirm).unwrap();
            }
            2 => break Some(value),
            tag => panic!("unexpected private response tag {tag}"),
        }
    };
    let output = process.0.take().unwrap().wait_with_output().unwrap();
    assert!(output.stdout.is_empty());
    if output.status.success() {
        assert!(output.stderr.is_empty());
        Ok(result.expect("successful response"))
    } else {
        assert!(result.is_none());
        Err(String::from_utf8(output.stderr).unwrap().trim().into())
    }
}
fn send_private(channel: &mut UnixStream, cipher: &LocalCipher, value: &serde_json::Value) {
    let envelope = cipher
        .seal(0, Zeroizing::new(serde_json::to_vec(value).unwrap()))
        .unwrap();
    channel
        .write_all(&(envelope.len() as u32).to_be_bytes())
        .unwrap();
    channel.write_all(&envelope).unwrap();
}
fn read_private(channel: &mut UnixStream, cipher: &LocalCipher) -> Option<(u8, serde_json::Value)> {
    let mut header = [0; 5];
    match channel.read_exact(&mut header) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return None,
        Err(e) => panic!("private account channel: {e}"),
    };
    let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
    assert!(length < 8192);
    let mut encrypted = vec![0; length];
    channel.read_exact(&mut encrypted).unwrap();
    let plaintext = cipher.open(header[0], &encrypted).unwrap();
    Some((header[0], serde_json::from_slice(&plaintext).unwrap()))
}
fn control() -> Control<'static> {
    Control::new(Instant::now() + Duration::from_secs(15), &|| false)
}
fn key() -> RegistryKey {
    RegistryKey::new(Zeroizing::new([9; 32])).unwrap()
}
fn commit(registry: &mut Registry, change: Option<Change<'_>>) -> serde_json::Value {
    let control = control();
    let prepared = registry.prepare(change, &control).unwrap();
    let expected = prepared.details()["sha256"].as_str().unwrap().to_owned();
    prepared.commit(&expected, &control).unwrap()
}
fn profile(pki: &Pki, id: &str, origin: &str) -> ServerProfile {
    ServerProfile::new(
        id,
        origin,
        "127.0.0.1".parse().unwrap(),
        &pki.pin(1),
        &hash(&pki.crls),
        std::str::from_utf8(&pki.root).unwrap(),
        std::str::from_utf8(&pki.crls).unwrap(),
    )
    .unwrap()
}
fn tls(pki: &Pki) -> Arc<ServerConfig> {
    let chain = CertificateDer::pem_slice_iter(&pki.chain[1])
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(&pki.keys[1]).unwrap();
    Arc::new(
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .unwrap(),
    )
}
fn serve(listener: TcpListener, config: Arc<ServerConfig>, body: &[u8]) -> Vec<u8> {
    use nix::poll::{PollFd, PollFlags, poll};
    let mut ready = [PollFd::new(listener.as_fd(), PollFlags::POLLIN)];
    assert_eq!(poll(&mut ready, 10_000u16).unwrap(), 1, "no TLS client");
    let (tcp, _) = listener.accept().unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut stream = StreamOwned::new(ServerConnection::new(config).unwrap(), tcp);
    let mut request = Vec::new();
    loop {
        let mut bytes = [0; 1024];
        match stream.read(&mut bytes) {
            Ok(0) | Err(_) => return request,
            Ok(n) => request.extend_from_slice(&bytes[..n]),
        };
        if request.windows(4).any(|s| s == b"\r\n\r\n") {
            break;
        }
        assert!(request.len() < 8192);
    }
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\n\r\n",
        body.len()
    );
    stream.write_all(response.as_bytes()).unwrap();
    stream.write_all(body).unwrap();
    stream.conn.send_close_notify();
    stream.flush().unwrap();
    request
}

#[test]
fn saved_public_server_can_be_inspected_without_contacting_it() {
    use serde_json::json;

    let pki = Pki::new();
    let origin = "https://peer.ekdys.test:1";
    let path = pki.record_path("not-used");
    let mut profile = json!({
        "id": "saved-server",
        "origin": origin,
        "address": "127.0.0.1",
        "certificate": pki.pin(1),
        "crl_sha256": hash(&pki.crls),
        "roots": std::str::from_utf8(&pki.root).unwrap(),
        "crls": std::str::from_utf8(&pki.crls).unwrap(),
    });
    let inspect = |value: &serde_json::Value| {
        cli_request(
            &path,
            "inspect-connection",
            None,
            Some(value.to_string().as_bytes()),
        )
    };
    assert_eq!(inspect(&profile).unwrap(), json!({"origin":origin}));
    profile["privateKey"] = json!("unexpected");
    assert_eq!(inspect(&profile).unwrap_err(), "server_request_invalid");
}

#[test]
fn gui_server_profile_checks_tls_without_reporting_session_traffic() {
    use serde_json::{Value, json};

    fn receive(output: &mut impl Read) -> Value {
        let mut size = [0; 4];
        output.read_exact(&mut size).unwrap();
        let size = u32::from_be_bytes(size) as usize;
        assert!((1..=16_384).contains(&size));
        let mut body = vec![0; size];
        output.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    let pki = Pki::new();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let origin = format!(
        "https://peer.ekdys.test:{}",
        listener.local_addr().unwrap().port()
    );
    let config = tls(&pki);
    let server = std::thread::spawn(move || serve(listener, config, br#"{"transport":"ready"}"#));
    let profile = json!({
        "id": "test",
        "origin": origin,
        "address": "127.0.0.1",
        "certificate": pki.pin(1),
        "crl_sha256": hash(&pki.crls),
        "roots": std::str::from_utf8(&pki.root).unwrap(),
        "crls": std::str::from_utf8(&pki.crls).unwrap(),
    });
    let mut process = Process(Some(
        Command::new(env!("CARGO_BIN_EXE_ekdys-cli"))
            .arg("gui")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    ));
    let child = process.0.as_mut().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let handshake = receive(&mut output);
    let mut local = profile.clone();
    local.as_object_mut().unwrap().remove("address");
    let missing_address = local.clone();
    local["origin"] = json!("https://localhost:2443");
    let mut explicit_local = local.clone();
    explicit_local["address"] = json!("127.0.0.1");
    let mut literal = local.clone();
    literal["origin"] = json!("https://127.0.0.1:2443");
    let mut bad_crl = local.clone();
    bad_crl["crl_sha256"] = json!("0".repeat(64));
    let mut no_roots = local.clone();
    no_roots.as_object_mut().unwrap().remove("roots");
    let mut null_address = local.clone();
    null_address["address"] = Value::Null;
    let mut local_digest = None;
    for (index, (selected, probe, error)) in [
        (&profile, false, None),
        (&profile, true, None),
        (&local, false, None),
        (&explicit_local, false, None),
        (&literal, false, None),
        (&missing_address, false, Some("server_address_invalid")),
        (&bad_crl, false, Some("server_revocation_invalid")),
        (&no_roots, false, Some("server_request_invalid")),
        (&null_address, false, Some("server_request_invalid")),
    ]
    .into_iter()
    .enumerate()
    {
        let sequence = index + 1;
        let profile = selected.to_string();
        let mut request = json!({
            "session": handshake["session"],
            "sequence": sequence,
            "operation": "server_profile",
            "bytes": profile.len(),
        });
        if probe {
            request["expectedOrigin"] = json!(origin);
        }
        let frame = request.to_string();
        input
            .write_all(&(frame.len() as u32).to_be_bytes())
            .unwrap();
        input.write_all(frame.as_bytes()).unwrap();
        input.write_all(profile.as_bytes()).unwrap();
        let response = receive(&mut output);
        assert_eq!(response["sequence"], sequence);
        if let Some(code) = error {
            assert_eq!(response["status"], "error");
            assert_eq!(response["code"], code);
            continue;
        }
        assert_eq!(response["status"], "server_profile");
        assert_eq!(response["origin"], selected["origin"]);
        let digest = response["connectionSha256"].as_str().unwrap();
        if selected["origin"] == local["origin"] {
            assert_eq!(
                *local_digest.get_or_insert_with(|| digest.to_owned()),
                digest
            );
        }
        assert!(response.get("traffic").is_none());
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    process.0.take();
    assert!(
        server
            .join()
            .unwrap()
            .starts_with(b"GET /health HTTP/1.1\r\n")
    );
}

#[test]
fn setup_reads_only_the_default_from_the_verified_record() {
    let pki = Pki::new();
    let directory = Directory::new(&pki);
    let path = directory.file();
    let init = cli(&path, "init", None, &[], None).unwrap();
    let initial_hash = init["sha256"].as_str().unwrap();
    assert_eq!(
        cli_request(&path, "show-default", Some(initial_hash), None).unwrap_err(),
        "server_default_missing",
    );

    let origin = "https://peer.ekdys.test:2443";
    let added = cli(
        &path,
        "add",
        Some(initial_hash),
        &["nas", origin, "127.0.0.1", &pki.pin(1), &hash(&pki.crls)],
        Some((&pki.root, &pki.crls)),
    )
    .unwrap();
    let selected = cli(&path, "default", added["sha256"].as_str(), &["nas"], None).unwrap();
    let credential = serde_json::json!({
        "id": "portable",
        "origin": origin,
        "address": "127.0.0.1",
        "certificate": pki.pin(1),
        "crl_sha256": hash(&pki.crls),
        "roots": std::str::from_utf8(&pki.root).unwrap(),
        "crls": std::str::from_utf8(&pki.crls).unwrap(),
    });
    let public =
        ekdys_cli::servers::ServerProfile::parse_public(&serde_json::to_vec(&credential).unwrap())
            .unwrap();
    assert_eq!(
        cli_request(&path, "show-default", selected["sha256"].as_str(), None).unwrap(),
        public.connection_reference(),
    );
    let mut substituted = credential.clone();
    substituted["certificate"] = pki.pin(2).into();
    let substituted =
        ekdys_cli::servers::ServerProfile::parse_public(&serde_json::to_vec(&substituted).unwrap())
            .unwrap();
    assert_ne!(
        public.connection_reference(),
        substituted.connection_reference()
    );
    let mut mixed = credential;
    mixed["roots"] = format!(
        "{}\n-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n",
        mixed["roots"].as_str().unwrap()
    )
    .into();
    assert!(matches!(
        ekdys_cli::servers::ServerProfile::parse_public(&serde_json::to_vec(&mixed).unwrap()),
        Err("server_roots_invalid")
    ));
    assert_eq!(
        cli_request(&path, "show-default", Some(initial_hash), None).unwrap_err(),
        "server_registry_hash_mismatch",
    );
    assert_eq!(
        cli_request(
            &path,
            "show-default",
            selected["sha256"].as_str(),
            Some(b"{}")
        )
        .unwrap_err(),
        "server_cancelled",
    );
}

#[test]
fn plugin_route_updates_only_the_exact_plugin_and_preserves_sign_in_default() {
    use serde_json::json;

    let pki = Pki::new();
    let directory = Directory::new(&pki);
    let path = directory.file();
    let package = package();
    let admitted = Package::read(&package).unwrap();
    let digest = ekdys_core::encoding::encode_hex(admitted.sha256());
    let default = "https://peer.ekdys.test:2443";
    let alternate = "https://peer.ekdys.test:3443";
    let mut registry = Registry::initialize(&path, PROFILE, key(), &control()).unwrap();
    commit(&mut registry, None);
    commit(
        &mut registry,
        Some(Change::Add(profile(&pki, "login", default))),
    );
    commit(
        &mut registry,
        Some(Change::Add(profile(&pki, "other", alternate))),
    );
    let saved = commit(&mut registry, Some(Change::Default(Some("login"))));
    registry.close().unwrap();
    let current = saved["sha256"].as_str().unwrap();
    let request = |expected, digest: &str, server: Option<&str>| {
        let body = json!({
            "operation": "plugin-route",
            "package": package,
            "sha256": digest,
            "server": server,
        });
        cli_request(
            &path,
            "plugin-route",
            Some(expected),
            Some(body.to_string().as_bytes()),
        )
    };
    assert_eq!(
        request(current, &digest, None).unwrap()["selected"],
        "default"
    );
    assert!(request(current, &"f".repeat(64), Some("other")).is_err());
    assert!(request(current, &digest, Some("local")).is_err());
    assert!(request(current, &digest, Some("missing")).is_err());
    let changed = request(current, &digest, Some("other")).unwrap();
    let updated = changed["sha256"].as_str().unwrap();
    assert!(request(current, &digest, None).is_err());
    let selected = request(updated, &digest, None).unwrap();
    assert_eq!(selected["selected"], "other");
    assert_eq!(selected["defaultOrigin"], default);
    assert_eq!(
        selected["servers"][0],
        json!({"id": "other", "origin": alternate})
    );
    let restored = request(updated, &digest, Some("default")).unwrap();
    let restored = request(restored["sha256"].as_str().unwrap(), &digest, None).unwrap();
    assert_eq!(restored["selected"], "default");
    assert_eq!(restored["defaultOrigin"], default);
}

#[test]
fn actual_cli_host_default_and_plugin_overrides_resolve_only_the_selected_target() {
    let pki = Pki::new();
    let directory = Directory::new(&pki);
    let path = directory.file();
    let package = package();
    let package = package.to_str().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let origin = format!("https://peer.ekdys.test:{}", address.port());
    let mut saved = cli(&path, "init", None, &[], None).unwrap();
    for id in ["nas-a", "nas-b"] {
        saved = cli(
            &path,
            "add",
            saved["sha256"].as_str(),
            &[id, &origin, "127.0.0.1", &pki.pin(1), &hash(&pki.crls)],
            Some((&pki.root, &pki.crls)),
        )
        .unwrap();
    }
    saved = cli(&path, "default", saved["sha256"].as_str(), &["nas-a"], None).unwrap();
    saved = cli(
        &path,
        "bind",
        saved["sha256"].as_str(),
        &[package, "cinema", "nas-a"],
        None,
    )
    .unwrap();
    saved = cli(&path, "default", saved["sha256"].as_str(), &["nas-b"], None).unwrap();
    saved = cli(
        &path,
        "bind",
        saved["sha256"].as_str(),
        &[package, "comics", "default"],
        None,
    )
    .unwrap();
    assert_eq!(
        saved["bindings"][0]["route"],
        serde_json::json!({"mode":"server","server":"nas-a"})
    );
    assert_eq!(
        saved["bindings"][1]["route"],
        serde_json::json!({"mode":"default"})
    );
    assert_eq!(
        cli(&path, "remove", saved["sha256"].as_str(), &["nas-a"], None)
            .err()
            .as_deref(),
        Some("server_in_use")
    );
    assert_eq!(
        cli(&path, "show", saved["sha256"].as_str(), &[], None).unwrap(),
        saved
    );
    let config = tls(&pki);
    std::thread::scope(|threads| {
        let owner = threads.spawn(|| serve(listener, config, br#"{"transport":"ready"}"#));
        let response = cli(
            &path,
            "probe",
            saved["sha256"].as_str(),
            &[package, "cinema"],
            None,
        )
        .unwrap();
        assert_eq!(
            response,
            serde_json::json!({"server":"nas-a","transport":"ready","accountAuthenticated":false})
        );
        let request = String::from_utf8(owner.join().unwrap()).unwrap();
        assert!(request.starts_with("GET /health HTTP/1.1\r\n"));
        assert!(request.contains(&format!("Host: peer.ekdys.test:{}\r\n", address.port())));
        assert!(!request.contains("Cookie:") && !request.contains("Authorization:"));
    });
    let bytes = fs::read(&path).unwrap();
    assert!(!bytes.windows(6).any(|s| s == b"cinema"));
}
#[test]
fn failed_selected_server_throws_without_contacting_default_or_rebinding() {
    let pki = Pki::new();
    let directory = Directory::new(&pki);
    let path = directory.file();
    let package = Package::read(&package()).unwrap();
    let unused = TcpListener::bind("127.0.0.1:0").unwrap();
    unused.set_nonblocking(true).unwrap();
    let alternative = format!(
        "https://peer.ekdys.test:{}",
        unused.local_addr().unwrap().port()
    );
    let refused = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!(
        "https://peer.ekdys.test:{}",
        refused.local_addr().unwrap().port()
    );
    drop(refused);
    let control = control();
    let mut registry = Registry::initialize(&path, PROFILE, key(), &control).unwrap();
    commit(&mut registry, None);
    commit(
        &mut registry,
        Some(Change::Add(profile(&pki, "selected", &origin))),
    );
    commit(
        &mut registry,
        Some(Change::Add(profile(&pki, "other", &alternative))),
    );
    commit(&mut registry, Some(Change::Default(Some("other"))));
    commit(
        &mut registry,
        Some(Change::Bind {
            package: &package,
            instance: "movie",
            destination: "selected",
        }),
    );
    let before = registry.details(&control).unwrap();
    assert_eq!(
        registry.probe(&package, "movie", &control).err(),
        Some("server_connect_failed")
    );
    assert_eq!(registry.details(&control).unwrap(), before);
    registry.close().unwrap();
    let package = crate::package();
    assert_eq!(
        cli(
            &path,
            "probe",
            before["sha256"].as_str(),
            &[package.to_str().unwrap(), "movie"],
            None
        )
        .err()
        .as_deref(),
        Some("server_connect_failed")
    );
    assert_eq!(
        unused.accept().err().unwrap().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
#[test]
fn certificate_pin_revocation_name_and_health_failures_never_become_login_success() {
    let pki = Pki::new();
    let directory = Directory::new(&pki);
    let package = Package::read(&package()).unwrap();
    for scenario in [
        "pin",
        "name",
        "revoked",
        "bad-health",
        "duplicate-health",
        "valid",
    ] {
        let path = directory.0.join(scenario);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let host = if scenario == "name" {
            "other.ekdys.test"
        } else {
            "peer.ekdys.test"
        };
        let origin = format!("https://{host}:{}", address.port());
        let pin = if scenario == "pin" {
            pki.pin(0)
        } else {
            pki.pin(1)
        };
        let crls = if scenario == "revoked" {
            pki.issue_crl("root", Some("1.pem"), false)
        } else {
            pki.crls.clone()
        };
        let server = ServerProfile::new(
            "selected",
            &origin,
            "127.0.0.1".parse().unwrap(),
            &pin,
            &hash(&crls),
            std::str::from_utf8(&pki.root).unwrap(),
            std::str::from_utf8(&crls).unwrap(),
        )
        .unwrap();
        let control = control();
        let mut registry = Registry::initialize(&path, PROFILE, key(), &control).unwrap();
        commit(&mut registry, Some(Change::Add(server)));
        commit(
            &mut registry,
            Some(Change::Bind {
                package: &package,
                instance: "selected",
                destination: "selected",
            }),
        );
        let config = tls(&pki);
        let body = match scenario {
            "bad-health" => br#"{"transport":"ready","accountAuthenticated":true}"#.as_slice(),
            "duplicate-health" => br#"{"transport":"ready","transport":"ready"}"#.as_slice(),
            _ => br#"{"transport":"ready"}"#.as_slice(),
        };
        std::thread::scope(|threads| {
            let owner = threads.spawn(|| serve(listener, config, body));
            let result = registry.probe(&package, "selected", &control);
            match scenario {
                "pin" => assert_eq!(result.err(), Some("server_certificate_mismatch")),
                "name" | "revoked" => assert_eq!(result.err(), Some("server_tls_failed")),
                "bad-health" | "duplicate-health" => {
                    assert_eq!(result.err(), Some("server_health_invalid"))
                }
                _ => assert_eq!(result.unwrap()["accountAuthenticated"], false),
            }
            let request = owner.join().unwrap();
            if matches!(scenario, "pin" | "name" | "revoked") {
                assert!(request.is_empty(), "no HTTP before authentication");
            }
        });
        registry.close().unwrap();
    }
}
#[test]
fn origin_injection_and_changed_package_are_refused_before_network() {
    let pki = Pki::new();
    for origin in [
        "http://peer.ekdys.test",
        "https://user@peer.ekdys.test",
        "https://peer.ekdys.test/path",
        "https://peer.ekdys.test?token=x",
        "https://peer.ekdys.test#x",
        "https://peer.ekdys.test:0",
        "https://peer.ekdys.test:0443",
        "https://peer.ekdys.test\r\nX: y",
    ] {
        assert_eq!(
            ServerProfile::new(
                "nas",
                origin,
                "127.0.0.1".parse().unwrap(),
                &pki.pin(1),
                &hash(&pki.crls),
                std::str::from_utf8(&pki.root).unwrap(),
                std::str::from_utf8(&pki.crls).unwrap()
            )
            .err()
            .map(|_| "rejected"),
            Some("rejected")
        );
    }
    let directory = Directory::new(&pki);
    let control = control();
    let mut registry = Registry::initialize(&directory.file(), PROFILE, key(), &control).unwrap();
    commit(&mut registry, None);
    let first = ekdys_package::Package::read(&package()).unwrap();
    let other = ekdys_package::Package::read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/peer-async-ts"),
    )
    .unwrap();
    commit(
        &mut registry,
        Some(Change::Bind {
            package: &first,
            instance: "local",
            destination: "local",
        }),
    );
    assert_eq!(
        registry.probe(&other, "local", &control).err(),
        Some("server_binding_package_changed")
    );
    registry.close().unwrap();
}

#[test]
fn replaced_target_while_probe_is_in_flight_rejects_delivery_then_explicit_reopen_recovers() {
    let pki = Pki::new();
    let replacement_pki = Pki::new();
    let directory = Directory::new(&pki);
    let path = directory.file();
    let package = Package::read(&package()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!(
        "https://peer.ekdys.test:{}",
        listener.local_addr().unwrap().port()
    );
    let control = control();
    let mut registry = Registry::initialize(&path, PROFILE, key(), &control).unwrap();
    commit(
        &mut registry,
        Some(Change::Add(profile(&pki, "selected", &origin))),
    );
    let saved = commit(
        &mut registry,
        Some(Change::Bind {
            package: &package,
            instance: "selected",
            destination: "selected",
        }),
    );
    // Independently prepare a valid replacement in a separate test directory.
    // Inject that committed ciphertext during delivery, without providing any
    // second-writer or lease-bypass interface in production.
    let candidate_directory = Directory::new(&replacement_pki);
    let candidate_path = candidate_directory.file();
    fs::write(&candidate_path, fs::read(&path).unwrap()).unwrap();
    fs::set_permissions(&candidate_path, fs::Permissions::from_mode(0o600)).unwrap();
    let mut candidate = Registry::open(
        &candidate_path,
        PROFILE,
        saved["sha256"].as_str().unwrap(),
        key(),
        &control,
    )
    .unwrap();
    let replacement_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let replacement_origin = format!(
        "https://peer.ekdys.test:{}",
        replacement_listener.local_addr().unwrap().port()
    );
    let replacement = commit(
        &mut candidate,
        Some(Change::Replace(profile(
            &replacement_pki,
            "selected",
            &replacement_origin,
        ))),
    );
    candidate.close().unwrap();
    let bytes = fs::read(&candidate_path).unwrap();
    let config = tls(&pki);
    std::thread::scope(|threads| {
        let owner = threads.spawn(|| {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut tls = StreamOwned::new(ServerConnection::new(config).unwrap(), tcp);
            let mut request = Vec::new();
            loop {
                let mut one = [0; 1];
                tls.read_exact(&mut one).unwrap();
                request.push(one[0]);
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            fs::rename(&path, directory.0.join("old")).unwrap();
            fs::write(&path, &bytes).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            tls.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 21\r\n\r\n{\"transport\":\"ready\"}",
            )
            .unwrap();
            tls.conn.send_close_notify();
            tls.flush().unwrap();
        });
        assert_eq!(
            registry.probe(&package, "selected", &control).err(),
            Some("server_registry_changed")
        );
        owner.join().unwrap();
    });
    registry.close().unwrap();
    assert_eq!(
        Registry::open(
            &path,
            PROFILE,
            saved["sha256"].as_str().unwrap(),
            key(),
            &control
        )
        .err(),
        Some("server_registry_hash_mismatch")
    );
    let registry = Registry::open(
        &path,
        PROFILE,
        replacement["sha256"].as_str().unwrap(),
        key(),
        &control,
    )
    .unwrap();
    assert_eq!(registry.details(&control).unwrap(), replacement);
    std::thread::scope(|threads| {
        let owner = threads.spawn(|| {
            serve(
                replacement_listener,
                tls(&replacement_pki),
                br#"{"transport":"ready"}"#,
            )
        });
        assert_eq!(
            registry.probe(&package, "selected", &control).unwrap()["server"],
            "selected"
        );
        assert!(owner.join().unwrap().starts_with(b"GET /health "));
    });
    registry.close().unwrap();
}

#[test]
fn host_default_changes_future_unoverridden_calls_while_explicit_plugin_target_stays_fixed() {
    let pki = Pki::new();
    let directory = Directory::new(&pki);
    let package = Package::read(&package()).unwrap();
    let control = control();
    let mut registry = Registry::initialize(&directory.file(), PROFILE, key(), &control).unwrap();
    let mut listeners = Vec::new();
    for id in ["nas-a", "nas-b"] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!(
            "https://peer.ekdys.test:{}",
            listener.local_addr().unwrap().port()
        );
        commit(&mut registry, Some(Change::Add(profile(&pki, id, &origin))));
        listeners.push(listener);
    }
    commit(&mut registry, Some(Change::Default(Some("nas-a"))));
    commit(
        &mut registry,
        Some(Change::Bind {
            package: &package,
            instance: "override",
            destination: "nas-a",
        }),
    );
    commit(
        &mut registry,
        Some(Change::Bind {
            package: &package,
            instance: "follow",
            destination: "default",
        }),
    );
    let config = tls(&pki);
    let second = listeners.pop().unwrap();
    let first = listeners.pop().unwrap();
    std::thread::scope(|threads| {
        let a = threads.spawn(|| {
            for _ in 0..2 {
                serve(
                    first.try_clone().unwrap(),
                    config.clone(),
                    br#"{"transport":"ready"}"#,
                );
            }
        });
        let b = threads.spawn(|| {
            for _ in 0..2 {
                serve(
                    second.try_clone().unwrap(),
                    config.clone(),
                    br#"{"transport":"ready"}"#,
                );
            }
        });
        assert_eq!(
            registry.probe(&package, "no-override", &control).unwrap()["server"],
            "nas-a"
        );
        commit(&mut registry, Some(Change::Default(Some("nas-b"))));
        assert_eq!(
            registry.probe(&package, "no-override", &control).unwrap()["server"],
            "nas-b"
        );
        assert_eq!(
            registry.probe(&package, "follow", &control).unwrap()["server"],
            "nas-b"
        );
        assert_eq!(
            registry.probe(&package, "override", &control).unwrap()["server"],
            "nas-a"
        );
        a.join().unwrap();
        b.join().unwrap();
    });
    registry.close().unwrap();
}

#[test]
fn actual_cli_replaces_target_and_trust_at_capacity_preserving_references_without_fallback() {
    let old = Pki::new();
    let new = Pki::new();
    let directory = Directory::new(&old);
    let path = directory.file();
    let control = control();
    let package_path = package();
    let package = Package::read(&package_path).unwrap();
    let unused = TcpListener::bind("127.0.0.1:0").unwrap();
    unused.set_nonblocking(true).unwrap();
    let old_origin = format!(
        "https://peer.ekdys.test:{}",
        unused.local_addr().unwrap().port()
    );
    let mut registry = Registry::initialize(&path, PROFILE, key(), &control).unwrap();
    // Replacement must work at the eight-profile limit without add/remove or
    // intermediate unbinding. Other profiles remain independently selected.
    for id in ["selected", "other", "c", "d", "e", "f", "g", "h"] {
        commit(
            &mut registry,
            Some(Change::Add(profile(&old, id, &old_origin))),
        );
    }
    commit(&mut registry, Some(Change::Default(Some("selected"))));
    for (instance, destination) in [
        ("explicit", "selected"),
        ("follow", "default"),
        ("local", "local"),
    ] {
        commit(
            &mut registry,
            Some(Change::Bind {
                package: &package,
                instance,
                destination,
            }),
        );
    }
    let before = registry.details(&control).unwrap();
    registry.close().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!(
        "https://peer.ekdys.test:{}",
        listener.local_addr().unwrap().port()
    );
    let pin = new.pin(1);
    let crl = hash(&new.crls);
    let after = cli(
        &path,
        "replace",
        before["sha256"].as_str(),
        &["selected", &origin, "127.0.0.1", &pin, &crl],
        Some((&new.root, &new.crls)),
    )
    .unwrap();
    assert_eq!(
        after["revision"].as_u64().unwrap(),
        before["revision"].as_u64().unwrap() + 1
    );
    assert_eq!(after["default"], before["default"]);
    assert_eq!(after["bindings"], before["bindings"]);
    assert_eq!(after["servers"].as_array().unwrap().len(), 8);
    assert_eq!(
        &after["servers"].as_array().unwrap()[1..],
        &before["servers"].as_array().unwrap()[1..]
    );
    assert_eq!(after["servers"][0]["origin"], origin);
    assert_eq!(after["servers"][0]["certificateSha256"], pin);
    assert_eq!(after["servers"][0]["crlSha256"], crl);
    assert_eq!(after["servers"][0]["rootsSha256"], hash(&new.root));
    assert_ne!(
        after["servers"][0]["rootsSha256"],
        before["servers"][0]["rootsSha256"]
    );
    assert_eq!(
        cli(&path, "show", before["sha256"].as_str(), &[], None)
            .err()
            .as_deref(),
        Some("server_registry_hash_mismatch")
    );
    let bytes = fs::read(&path).unwrap();
    assert_eq!(
        cli(
            &path,
            "replace",
            after["sha256"].as_str(),
            &["missing", &origin, "127.0.0.1", &pin, &crl],
            Some((&new.root, &new.crls))
        )
        .err()
        .as_deref(),
        Some("server_not_found")
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    std::thread::scope(|threads| {
        // Old certificate/root is no longer accepted even on the selected new
        // endpoint. No GET may precede authentication; no alternate target.
        let failed = threads.spawn(|| {
            serve(
                listener.try_clone().unwrap(),
                tls(&old),
                br#"{"transport":"ready"}"#,
            )
        });
        assert_eq!(
            cli(
                &path,
                "probe",
                after["sha256"].as_str(),
                &[package_path.to_str().unwrap(), "explicit"],
                None
            )
            .err()
            .as_deref(),
            Some("server_tls_failed")
        );
        assert!(failed.join().unwrap().is_empty());
        let ready = threads.spawn(|| {
            for _ in 0..3 {
                assert!(
                    serve(
                        listener.try_clone().unwrap(),
                        tls(&new),
                        br#"{"transport":"ready"}"#
                    )
                    .starts_with(b"GET /health ")
                );
            }
        });
        for instance in ["explicit", "follow", "no-override"] {
            let result = cli(
                &path,
                "probe",
                after["sha256"].as_str(),
                &[package_path.to_str().unwrap(), instance],
                None,
            )
            .unwrap();
            assert_eq!(result["server"], "selected");
            assert_eq!(result["accountAuthenticated"], false);
        }
        ready.join().unwrap();
    });
    assert_eq!(
        unused.accept().err().unwrap().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(
        cli(
            &path,
            "probe",
            after["sha256"].as_str(),
            &[package_path.to_str().unwrap(), "local"],
            None
        )
        .err()
        .as_deref(),
        Some("server_binding_local")
    );
    assert_eq!(
        cli(&path, "show", after["sha256"].as_str(), &[], None).unwrap(),
        after
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn authenticated_replace_requires_complete_unique_known_fields_and_preserves_source_on_refusal() {
    let pki = Pki::new();
    let directory = Directory::new(&pki);
    let path = directory.file();
    let mut registry = Registry::initialize(&path, PROFILE, key(), &control()).unwrap();
    let saved = commit(
        &mut registry,
        Some(Change::Add(profile(
            &pki,
            "selected",
            "https://peer.ekdys.test",
        ))),
    );
    registry.close().unwrap();
    let expected = saved["sha256"].as_str();
    let bytes = fs::read(&path).unwrap();
    let valid = serde_json::json!({"operation":"replace","id":"selected","origin":"https://peer.ekdys.test","address":"127.0.0.1","certificate":pki.pin(1),"crl_sha256":hash(&pki.crls),"roots":std::str::from_utf8(&pki.root).unwrap(),"crls":std::str::from_utf8(&pki.crls).unwrap()});
    for field in [
        "id",
        "origin",
        "address",
        "certificate",
        "crl_sha256",
        "roots",
        "crls",
    ] {
        let mut request = valid.clone();
        request.as_object_mut().unwrap().remove(field);
        assert_eq!(
            cli_request(
                &path,
                "change",
                expected,
                Some(&serde_json::to_vec(&request).unwrap())
            )
            .err()
            .as_deref(),
            Some("server_request_invalid")
        );
        let json = serde_json::to_string(&valid).unwrap();
        let duplicate = format!(
            "{{{}:{},{}",
            serde_json::to_string(field).unwrap(),
            serde_json::to_string(&valid[field]).unwrap(),
            &json[1..]
        );
        assert_eq!(
            cli_request(&path, "change", expected, Some(duplicate.as_bytes()))
                .err()
                .as_deref(),
            Some("server_request_invalid")
        );
    }
    let mut unknown = valid.clone();
    unknown["extra"] = serde_json::json!(true);
    for request in [unknown, serde_json::json!([valid.clone()])] {
        assert_eq!(
            cli_request(
                &path,
                "change",
                expected,
                Some(&serde_json::to_vec(&request).unwrap())
            )
            .err()
            .as_deref(),
            Some("server_request_invalid")
        );
    }
    assert_eq!(
        cli_request(
            &path,
            "probe",
            expected,
            Some(&serde_json::to_vec(&valid).unwrap())
        )
        .err()
        .as_deref(),
        Some("server_request_invalid")
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(cli(&path, "show", expected, &[], None).unwrap(), saved);
}

#[path = "servers/media.rs"]
mod media;
