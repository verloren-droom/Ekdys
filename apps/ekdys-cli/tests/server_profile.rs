//! Public profile checks through a real CLI and synthetic IPv4 loopback TLS.
#[path = "../../../tests/support/peer_pki.rs"]
mod pki;

#[cfg(any(unix, windows))]
#[path = "server_profile/account_commands.rs"]
mod account_commands;
#[cfg(any(unix, windows))]
#[path = "server_profile/peer_commands.rs"]
mod peer_commands;
#[cfg(any(unix, windows))]
#[path = "server_profile/private_channel.rs"]
mod private_channel;

use ekdys_core::encoding::encode_hex;
use ekdys_peer::account::{management, password, services};
use pki::{Pki, hash};
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const INSTANCE: [u8; 32] = [1; 32];
const DEPLOYMENT: [u8; 32] = [2; 32];

fn cli() -> Command {
    let cli = std::env::var_os("EKDYS_TEST_INSTALLED_CLI").map_or_else(
        || PathBuf::from(env!("CARGO_BIN_EXE_ekdys-cli")),
        PathBuf::from,
    );
    Command::new(cli)
}

fn run(path: &Path) -> Output {
    cli()
        .args(["server", "check-public"])
        .arg(path)
        .output()
        .unwrap()
}

fn gui_profile(operation: &str, origin: Option<&str>, bytes: &[u8]) -> Output {
    let mut child = cli()
        .args(["server", "public-profile", operation])
        .args(origin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn gui_public_profile_reads_only_the_requested_snapshot_before_network() {
    let pki = Pki::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let selected = profile(&listener, &pki);
    let profile = selected.to_string();
    let output = gui_profile("inspect", None, profile.as_bytes());
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "server_profile");
    assert_eq!(reply["origin"], selected["origin"]);
    assert_eq!(reply.as_object().unwrap().len(), 3);
    let digest = reply["connectionSha256"].as_str().unwrap();
    assert!(ekdys_core::encoding::parse_hex::<32>(digest).is_some());
    refused(
        gui_profile(
            "check",
            Some("https://peer.ekdys.test:1"),
            profile.as_bytes(),
        ),
        "server_origin_mismatch",
    );
    refused(
        gui_profile("inspect", None, b"{}{}"),
        "server_request_invalid",
    );
    refused(
        gui_profile("inspect", None, &vec![b' '; 131_073]),
        "server_request_invalid",
    );
    assert!(matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    drop(listener);
    refused(
        gui_profile("check", selected["origin"].as_str(), profile.as_bytes()),
        "server_connect_failed",
    );
}

fn refused(output: Output, diagnostic: &str) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(String::from_utf8_lossy(&output.stderr).trim(), diagnostic);
}

fn ready(output: Output, origin: &Value) {
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stderr.is_empty());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result, json!({"origin":origin, "transport":"ready"}));
}

fn profile(listener: &TcpListener, pki: &Pki) -> Value {
    json!({
        "id": "test",
        "origin": format!("https://peer.ekdys.test:{}", listener.local_addr().unwrap().port()),
        "address": "127.0.0.1",
        "certificate": pki.pin(0),
        "crl_sha256": hash(&pki.crls),
        "roots": std::str::from_utf8(&pki.root).unwrap(),
        "crls": std::str::from_utf8(&pki.crls).unwrap(),
    })
}

fn serve(
    listener: TcpListener,
    pki: &Pki,
    alpn: &[u8],
    operation: impl FnOnce(&mut StreamOwned<ServerConnection, TcpStream>) -> io::Result<()>,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    let tcp = loop {
        match listener.accept() {
            Ok((tcp, _)) => break tcp,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    };
    tcp.set_nonblocking(false)?;
    tcp.set_read_timeout(Some(Duration::from_secs(3)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(3)))?;
    let chain = CertificateDer::pem_slice_iter(pki.chain(0))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(&pki.key(0)).unwrap();
    let mut config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .unwrap();
    config.alpn_protocols = vec![alpn.to_vec()];
    let mut stream = StreamOwned::new(ServerConnection::new(Arc::new(config)).unwrap(), tcp);
    operation(&mut stream)
}

#[test]
fn health_check_requires_pinned_tls_and_an_exact_response() {
    let pki = Pki::new();
    let path = pki.record_path("配置").with_file_name("服务.json");
    for (case, diagnostic, body) in [
        ("ready", None, r#"{"transport":"ready"}"#),
        (
            "invalid health",
            Some("server_health_invalid"),
            r#"{"transport":"wrong"}"#,
        ),
        ("wrong pin", Some("server_certificate_mismatch"), ""),
        ("wrong name", Some("server_tls_failed"), ""),
        ("untrusted CA", Some("server_tls_failed"), ""),
        ("revoked leaf", Some("server_tls_failed"), ""),
        ("wrong protocol", Some("server_tls_failed"), ""),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut selected = profile(&listener, &pki);
        match case {
            "wrong pin" => selected["certificate"] = pki.pin(1).into(),
            "wrong name" => {
                selected["origin"] = format!(
                    "https://other.ekdys.test:{}",
                    listener.local_addr().unwrap().port()
                )
                .into();
            }
            "untrusted CA" => {
                selected["roots"] = std::str::from_utf8(&pki.other_root).unwrap().into()
            }
            "revoked leaf" => {
                let crl = pki.issue_crl("root", Some("0.pem"), false);
                selected["crl_sha256"] = hash(&crl).into();
                selected["crls"] = std::str::from_utf8(&crl).unwrap().into();
            }
            _ => {}
        }
        let alpn: &[u8] = if case == "wrong protocol" {
            b"ekdys-peer/1"
        } else {
            b"http/1.1"
        };
        fs::write(&path, selected.to_string()).unwrap();
        thread::scope(|scope| {
            let peer = scope.spawn(|| {
                serve(listener, &pki, alpn, |stream| {
                    let mut request = Vec::new();
                    let mut byte = [0];
                    while !request.ends_with(b"\r\n\r\n") {
                        assert!(request.len() < 8192);
                        if let Err(error) = stream.read_exact(&mut byte) {
                            assert!(body.is_empty() && request.is_empty(), "{case}");
                            return Err(error);
                        }
                        request.push(byte[0]);
                    }
                    assert!(!body.is_empty());
                    assert!(request.starts_with(b"GET /health HTTP/1.1\r\n"));
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )?;
                    stream.conn.send_close_notify();
                    stream.flush()
                })
            });
            let output = run(&path);
            let peer_result = peer.join().unwrap();
            if body.is_empty() {
                assert!(peer_result.is_err());
            } else {
                peer_result.unwrap();
            }
            match diagnostic {
                Some(code) => refused(output, code),
                None => ready(output, &selected["origin"]),
            }
        });
    }
}

#[test]
fn account_check_uses_selected_protocol_scope_instance_and_deployment() {
    let pki = Pki::new();
    let path = pki.record_path("account").with_file_name("profile.json");
    for (administrator, wrong_deployment, discover) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut selected = profile(&listener, &pki);
        let origin = selected["origin"].clone();
        selected["account_authority"] = encode_hex(&INSTANCE).into();
        selected["account_deployment"] = encode_hex(if wrong_deployment {
            &[3; 32]
        } else {
            &DEPLOYMENT
        })
        .into();
        let (alpn, scope): (&[u8], &str) = if administrator {
            selected["account_role"] = "administrator".into();
            (b"ekdys-peer/1", management::PASSWORD_SCOPE)
        } else {
            if !discover {
                selected = json!({"formatVersion":1, "account":selected});
            }
            (
                ekdys_peer::account::live::ALPN,
                "dev.ekdys.account-live-password-only",
            )
        };
        fs::write(&path, selected.to_string()).unwrap();
        thread::scope(|threads| {
            let peer = threads.spawn(|| {
                serve(listener, &pki, alpn, |stream| {
                    let mut preface = b"EkdysPeer\x01".to_vec();
                    preface.push(u8::try_from(scope.len()).unwrap());
                    preface.extend_from_slice(scope.as_bytes());
                    let mut offered = vec![0; preface.len()];
                    stream.read_exact(&mut offered)?;
                    assert_eq!(offered, preface);
                    stream.write_all(&preface)?;
                    stream.flush()?;
                    let mut length = [0; 4];
                    stream.read_exact(&mut length)?;
                    let size = u32::from_be_bytes(length) as usize;
                    assert!(size <= 256);
                    let mut body = vec![0; size];
                    stream.read_exact(&mut body)?;
                    if discover {
                        let (identity, with_policy) = services::selection(&body).unwrap().unwrap();
                        assert_eq!(identity[..32], INSTANCE);
                        assert_eq!(identity[32..], DEPLOYMENT);
                        assert!(with_policy);
                        let routes = json!({
                            "registration": {"authority":encode_hex(&INSTANCE),"port":2101,
                                "mailConfigured":true,"approvalRequired":false},
                            "administrator": {"authority":encode_hex(&[3;32]),"port":2102,
                                "selectors":[encode_hex(&[4;32])]}
                        })
                        .to_string();
                        stream.write_all(&(routes.len() as u32).to_be_bytes())?;
                        stream.write_all(routes.as_bytes())?;
                    } else {
                        let verified = password::accept_probe(&body, &INSTANCE, &DEPLOYMENT);
                        if wrong_deployment {
                            assert_eq!(verified, Err("account_unauthorized"));
                        } else {
                            assert_eq!(verified, Ok(true));
                            stream.write_all(&length)?;
                            stream.write_all(&body)?;
                        }
                    }
                    stream.conn.send_close_notify();
                    stream.flush()?;
                    if !wrong_deployment {
                        assert_eq!(stream.read(&mut [0])?, 0);
                    }
                    Ok(())
                })
            });
            let output = if discover {
                gui_profile("discover", origin.as_str(), selected.to_string().as_bytes())
            } else {
                run(&path)
            };
            peer.join().unwrap().unwrap();
            if wrong_deployment {
                refused(output, "peer_transport_failed");
            } else if discover {
                assert!(output.status.success(), "{:?}", output.stderr);
                assert!(output.stderr.is_empty());
                let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(reply["status"], "server_profile");
                assert_eq!(reply["origin"], origin);
                assert_eq!(reply["passwordOnly"], true);
                assert!(output.stdout.len() <= 4096);
                let routes = &reply["services"];
                assert_eq!(routes["registration"]["mailConfigured"], true);
                assert_eq!(routes["registration"]["approvalRequired"], false);
                assert_eq!(
                    routes["administrator"]["selectors"],
                    json!([encode_hex(&[4; 32])])
                );
                for (entry, fields) in [
                    (
                        "registration",
                        json!({"registration_authority":encode_hex(&INSTANCE),
                        "registration_port":"2101"}),
                    ),
                    (
                        "administrator",
                        json!({"account_authority":encode_hex(&[3;32]),
                        "account_role":"administrator","origin":"https://peer.ekdys.test:2102"}),
                    ),
                ] {
                    assert_eq!(routes[entry]["fields"], fields);
                    let mut merged = selected.clone();
                    merged
                        .as_object_mut()
                        .unwrap()
                        .extend(fields.as_object().unwrap().clone());
                    let inspected = gui_profile("inspect", None, merged.to_string().as_bytes());
                    let actual: Value = serde_json::from_slice(&inspected.stdout).unwrap();
                    assert_eq!(
                        routes[entry]["connectionSha256"],
                        actual["connectionSha256"]
                    );
                    assert_ne!(reply["connectionSha256"], actual["connectionSha256"]);
                }
            } else {
                ready(output, &origin);
            }
        });
    }
}

#[test]
fn invalid_or_over_budget_profile_fails_before_network() {
    let pki = Pki::new();
    let path = pki.record_path("invalid").with_file_name("profile.json");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let valid = profile(&listener, &pki);
    for bytes in [
        format!(r#"{{"formatVersion":1,"account":{valid},"account":{valid}}}"#).into_bytes(),
        format!(r#"{{"sessionToken":"fixture", "formatVersion":1,"account":{valid}}}"#)
            .into_bytes(),
        b"[]".to_vec(),
    ] {
        fs::write(&path, bytes).unwrap();
        refused(run(&path), "server_request_invalid");
    }
    let mut account = valid.clone();
    account["account_authority"] = encode_hex(&INSTANCE).into();
    account["account_deployment"] = encode_hex(&DEPLOYMENT).into();
    account["account_role"] = Value::Null;
    fs::write(
        &path,
        json!({"formatVersion":1,"account":account}).to_string(),
    )
    .unwrap();
    refused(run(&path), "server_profile_invalid");
    fs::write(&path, vec![b' '; 131_073]).unwrap();
    refused(run(&path), "server_profile_size");
    assert!(matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    drop(listener);
    fs::write(&path, valid.to_string()).unwrap();
    refused(run(&path), "server_connect_failed");
}
