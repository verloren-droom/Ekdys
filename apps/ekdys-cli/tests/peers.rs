#![cfg(unix)]
//! Actual TLS peers and actual CLI processes; all credentials/data are synthetic.
#[path = "peers/record.rs"]
mod records;
#[path = "peers/service.rs"]
mod service;
mod support;
#[path = "peers/transport.rs"]
mod transport;

use ekdys_cli::host::peers::{MAX_PLUGIN_PEER_BYTES, Selection};
use ekdys_cli::peers::{
    Control, Listener, MAX_PAYLOAD_BYTES, MAX_REVOCATION_BYTES, Reference, Revocations,
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener},
    sync::{
        Arc, PoisonError, RwLock, RwLockReadGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use support::*;

#[test]
fn trusted_async_adapter_rejects_framing_faults_late_consent_and_reaps_its_process() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/peers/binding.test.mjs");
    let output = std::process::Command::new("node")
        .arg("--test")
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "synthetic adapter: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn real_async_sdk_binds_original_package_and_recovers_after_refusal_expiry_and_abort() {
    let pki = Pki::new();
    for scenario in ["deny", "no-ui", "expired-approval", "abort-listen"] {
        let mut call = Cli::sdk(&pki, (1, 0), local(0), true, b"not released", scenario);
        if scenario == "abort-listen" {
            let address = call.ready();
            assert!(address.port() > 0);
        }
        // Synthetic terminal result, distinct from a product success frame.
        let mut header = [0; 5];
        call.channel.read_exact(&mut header).unwrap();
        assert_eq!(header[0], 8);
        let mut code = vec![0; u32::from_be_bytes(header[1..].try_into().unwrap()) as usize];
        call.channel.read_exact(&mut code).unwrap();
        assert!(code.len() < 64);
        let output = call.finish();
        assert!(
            output.status.success(),
            "SDK controller failed: {:?}",
            output.stderr
        );
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
    for length in [0, MAX_PLUGIN_PEER_BYTES] {
        let body = vec![0xa5; length];
        let mut server = Cli::sdk(&pki, (1, 0), local(0), true, &body, "normal");
        let address = server.ready();
        let mut client = Cli::sdk(&pki, (0, 1), address, false, b"fresh sdk request", "normal");
        assert_eq!(client.ready(), address);
        assert_eq!(client.receive(), body);
        assert_eq!(server.receive(), b"fresh sdk request");
        for output in [client.finish(), server.finish()] {
            assert!(
                output.status.success(),
                "SDK controller failed: {:?}",
                output.stderr
            );
            assert!(output.stdout.is_empty() && output.stderr.is_empty());
        }
    }
}

#[test]
fn revocation_material_requires_independent_bounded_selection_before_network_use() {
    let pki = Pki::new();
    assert_eq!(
        Revocations::new(&"A".repeat(64), &pki.crls).err(),
        Some("peer_revocation_reference_invalid")
    );
    assert_eq!(
        Revocations::new(&"0".repeat(64), &pki.crls).err(),
        Some("peer_revocation_reference_mismatch")
    );
    for material in [
        Vec::new(),
        vec![0; MAX_REVOCATION_BYTES + 1],
        b"not a PEM revocation list".to_vec(),
        pki.crls.repeat(5),
        b"-----BEGIN X509 CRL-----\n?\n-----END X509 CRL-----\n".to_vec(),
    ] {
        assert_eq!(
            Revocations::new(&hash(&material), &material).err(),
            Some("peer_revocation_invalid")
        );
    }
    // Valid PEM must also pass the mature verifier's DER parser.
    assert_eq!(
        pki.with_crls(
            0,
            1,
            b"-----BEGIN X509 CRL-----\nAA==\n-----END X509 CRL-----\n"
        )
        .err(),
        Some("peer_revocation_invalid")
    );
    let mut boundary = pki.crls.clone();
    boundary.resize(MAX_REVOCATION_BYTES, b'\n');
    assert!(pki.with_crls(0, 1, &boundary).is_ok());
    let (client, server) = exchange(&pki, b"after rejected material", b"fresh selection");
    assert!(client.is_ok() && server.is_ok());
}

#[test]
fn revocation_checks_both_roles_and_entire_chain_then_new_valid_peers_recover() {
    for intermediate in [false, true] {
        let pki = if intermediate {
            Pki::with_intermediate()
        } else {
            Pki::new()
        };
        let issuer = if intermediate { "intermediate" } else { "root" };
        for checking_client in [false, true] {
            for failure in [
                "revoked",
                "unknown",
                "signature",
                "expired",
                "missing_issuer",
                "missing_root",
                "revoked_ca",
            ] {
                if !intermediate
                    && matches!(failure, "missing_issuer" | "missing_root" | "revoked_ca")
                {
                    continue;
                }
                let mut crls = match failure {
                    "revoked" => pki.issue_crl(
                        issuer,
                        Some(if checking_client { "1.pem" } else { "0.pem" }),
                        false,
                    ),
                    "unknown" => pki.issue_crl("other", None, false),
                    "signature" => pki.bad_crl_signature(),
                    "expired" => pki.issue_crl(issuer, None, true),
                    "missing_issuer" => pki.issue_crl("root", None, false),
                    "missing_root" => pki.issue_crl("intermediate", None, false),
                    "revoked_ca" => pki.issue_crl("root", Some("intermediate.pem"), false),
                    _ => unreachable!(),
                };
                if intermediate && matches!(failure, "revoked" | "expired") {
                    crls.extend(pki.issue_crl("root", None, false));
                }
                if intermediate && matches!(failure, "revoked_ca" | "signature") {
                    crls.extend(pki.issue_crl("intermediate", None, false));
                }
                let client = pki
                    .with_crls(0, 1, if checking_client { &crls } else { &pki.crls })
                    .unwrap();
                let server = pki
                    .with_crls(1, 0, if checking_client { &pki.crls } else { &crls })
                    .unwrap();
                let stop = || false;
                let started = Instant::now();
                let control = Control::new(started, &stop);
                let listener = Listener::bind(local(0), &control).unwrap();
                let address = listener.local_addr().unwrap();
                std::thread::scope(|s| {
                    let other = s.spawn(|| {
                        let stop = || false;
                        listener.exchange(
                            server,
                            b"never released reply",
                            &Control::new(started, &stop),
                        )
                    });
                    let client = client.connect(
                        address,
                        "peer.ekdys.test",
                        b"never released request",
                        &control,
                    );
                    let server = other.join().unwrap();
                    let (checked, remote) = if checking_client {
                        (client, server)
                    } else {
                        (server, client)
                    };
                    assert_eq!(
                        checked.err(),
                        Some("peer_tls_rejected"),
                        "{intermediate}/{checking_client}/{failure}"
                    );
                    assert!(
                        remote.is_err(),
                        "{intermediate}/{checking_client}/{failure}"
                    );
                    assert_ne!(remote.err(), Some("peer_exchange_unknown"), "{failure}");
                });
                // The consumed listener has returned and both owned TLS ends
                // have finished. Its old ephemeral port may already belong to
                // another concurrent test: connecting to that number probes an
                // unrelated owner and can steal its single accepted connection.
                // Verify recovery through a fresh authenticated exchange.
                let (client, server) = exchange(&pki, b"after refusal", b"new legal reply");
                assert_eq!(&**client.as_ref().unwrap(), b"new legal reply");
                assert_eq!(&**server.as_ref().unwrap(), b"after refusal");
            }
        }
        // Fresh independently selected material, with the same production path.
        let fresh = if intermediate {
            Pki::with_intermediate()
        } else {
            Pki::new()
        };
        let (client, server) = exchange(&fresh, b"new certificate", b"new approval");
        assert!(client.is_ok() && server.is_ok());
    }
}

#[test]
fn cli_revocation_rejects_before_payload_for_raw_and_plugin_calls_then_recovers() {
    for plugin in [false, true] {
        for revoked in ["0.pem", "1.pem"] {
            let mut pki = Pki::new();
            pki.crls = pki.issue_crl("root", Some(revoked), false);
            let create = if plugin { Cli::plugin } else { Cli::new };
            let mut server = create(&pki, 1, 0, local(0), true, b"must not release reply");
            let address = if plugin {
                server.approve_plugin(&pki, 0, b"must not release reply")
            } else {
                server.approve()
            };
            let mut client = create(&pki, 0, 1, address, false, b"must not release request");
            if plugin {
                client.approve_plugin(&pki, 1, b"must not release request");
            } else {
                client.approve();
            }
            let client = client.finish();
            let server = server.finish();
            assert!(!client.status.success() && !server.status.success());
            let checked = if revoked == "1.pem" { &client } else { &server };
            assert_eq!(checked.stderr, b"peer_tls_rejected\n");
            for output in [&client, &server] {
                assert!(output.stdout.is_empty());
                assert_ne!(output.stderr, b"peer_exchange_unknown\n");
            }
        }
        let pki = Pki::new();
        let create = if plugin { Cli::plugin } else { Cli::new };
        let mut server = create(&pki, 1, 0, local(0), true, b"new reply");
        let address = if plugin {
            server.approve_plugin(&pki, 0, b"new reply")
        } else {
            server.approve()
        };
        let mut client = create(&pki, 0, 1, address, false, b"new request");
        if plugin {
            client.approve_plugin(&pki, 1, b"new request");
            assert_eq!(client.receive_plugin()["payloadHex"], "6e6577207265706c79");
            assert_eq!(
                server.receive_plugin()["payloadHex"],
                "6e65772072657175657374"
            );
        } else {
            client.approve();
            assert_eq!(client.receive(), b"new reply");
            assert_eq!(server.receive(), b"new request");
        }
        assert!(client.finish().status.success() && server.finish().status.success());
    }
}

#[test]
fn binary_empty_and_maximum_exchange_close_and_fresh_calls_recover() {
    let pki = Pki::new();
    for length in [0, 7, MAX_PAYLOAD_BYTES] {
        let sent: Vec<_> = (0..length).map(|n| n as u8).collect();
        let reply: Vec<_> = (0..length).map(|n| 255 - n as u8).collect();
        let stop = || false;
        let started = Instant::now();
        let control = Control::new(started, &stop);
        let listener = Listener::bind(local(0), &control).unwrap();
        let address = listener.local_addr().unwrap();
        let server = pki.pair(1, 0, SCOPE);
        let client = pki.pair(0, 1, SCOPE);
        std::thread::scope(|s| {
            let server = s.spawn(|| {
                let stop = || false;
                listener.exchange(server, &reply, &Control::new(started, &stop))
            });
            let received = client.connect(address, "peer.ekdys.test", &sent, &control);
            let accepted = server.join().unwrap();
            assert_eq!(&**received.as_ref().unwrap(), &reply);
            assert_eq!(&**accepted.as_ref().unwrap(), &sent);
        });
        // Both owners have completed close_notify and joined. Port rebinding
        // cannot distinguish TIME_WAIT or another test reusing this address.
    }
}

#[test]
fn independently_selected_identity_name_root_and_scope_refuse_then_recover() {
    let pki = Pki::new();
    for failure in ["client_pin", "server_pin", "name", "root", "scope"] {
        let stop = || false;
        let started = Instant::now();
        let control = Control::new(started, &stop);
        let listener = Listener::bind(local(0), &control).unwrap();
        let address = listener.local_addr().unwrap();
        let server = pki.pair(1, if failure == "client_pin" { 2 } else { 0 }, SCOPE);
        let reference = Reference::new(
            &pki.pin(if failure == "server_pin" { 2 } else { 1 }),
            if failure == "scope" {
                "dev.ekdys.other"
            } else {
                SCOPE
            },
        )
        .unwrap();
        let client = pki.with_reference(
            0,
            reference,
            if failure == "root" {
                &pki.other_root
            } else {
                &pki.root
            },
        );
        std::thread::scope(|s| {
            let other = s.spawn(|| {
                let stop = || false;
                listener.exchange(
                    server,
                    b"must not be released",
                    &Control::new(started, &stop),
                )
            });
            let result = client.connect(
                address,
                if failure == "name" {
                    "wrong.ekdys.test"
                } else {
                    "peer.ekdys.test"
                },
                b"must not be released",
                &control,
            );
            let remote = other.join().unwrap();
            assert!(result.is_err(), "{failure}");
            assert!(remote.is_err(), "{failure}");
            assert_ne!(result.err(), Some("peer_exchange_unknown"), "{failure}");
            assert_ne!(remote.err(), Some("peer_exchange_unknown"), "{failure}");
        });
    }
    let (client, server) = exchange(&pki, b"fresh local", b"fresh remote");
    assert_eq!(client.unwrap().as_slice(), b"fresh remote");
    assert_eq!(server.unwrap().as_slice(), b"fresh local");
}

#[test]
fn cancellation_during_handshake_and_absolute_expiry_release_resources() {
    let pki = Pki::new();
    let stopped = Arc::new(AtomicBool::new(false));
    let listener = TcpListener::bind(local(0)).unwrap();
    let address = match listener.local_addr().unwrap() {
        std::net::SocketAddr::V4(a) => a,
        _ => unreachable!(),
    };
    let pair = pki.pair(0, 1, SCOPE);
    std::thread::scope(|s| {
        let stop = stopped.clone();
        let task = s.spawn(move || {
            let cancelled = || stop.load(Ordering::Acquire);
            pair.connect(
                address,
                "peer.ekdys.test",
                b"not released",
                &Control::new(Instant::now(), &cancelled),
            )
        });
        let (stream, _) = listener.accept().unwrap();
        let start = Instant::now();
        stopped.store(true, Ordering::Release);
        let result = task.join().unwrap();
        if let Err(error) = stream.shutdown(Shutdown::Both) {
            assert_eq!(error.kind(), std::io::ErrorKind::NotConnected);
        }
        assert_eq!(result.err(), Some("peer_cancelled"));
        assert!(start.elapsed() < Duration::from_secs(1));
    });
    drop(listener);
    let no = || false;
    let expired = Control::new(Instant::now() - Duration::from_secs(16), &no);
    assert_eq!(
        Listener::bind(local(0), &expired).err().map(|_| "expired"),
        Some("expired")
    );
    assert_eq!(
        pki.pair(0, 1, SCOPE)
            .connect(address, "peer.ekdys.test", b"", &expired)
            .err(),
        Some("peer_deadline_exceeded")
    );
    let control = Control::new(Instant::now(), &no);
    assert_eq!(
        pki.pair(0, 1, SCOPE)
            .connect(
                address,
                "peer.ekdys.test",
                &vec![0; MAX_PAYLOAD_BYTES + 1],
                &control
            )
            .err(),
        Some("peer_payload_too_large")
    );
    for address in ["0.0.0.0:1", "224.0.0.1:1", "255.255.255.255:1"] {
        assert_eq!(
            Listener::bind(address.parse().unwrap(), &control)
                .err()
                .map(|_| "invalid"),
            Some("invalid")
        );
    }
    assert_eq!(
        Reference::new(&"a".repeat(64), "not a plugin-shaped scope")
            .err()
            .map(|_| "bad"),
        Some("bad")
    );
    assert_eq!(
        Reference::new(&"A".repeat(64), SCOPE).err().map(|_| "bad"),
        Some("bad")
    );
    let (client, server) = exchange(&pki, b"new", b"valid");
    assert!(client.is_ok() && server.is_ok());
}

#[test]
fn authenticated_oversize_truncation_and_trailing_data_keep_release_unknown() {
    let pki = Pki::new();
    for fault in ["oversize", "truncated", "trailing"] {
        let listener = TcpListener::bind(local(0)).unwrap();
        let address = match listener.local_addr().unwrap() {
            std::net::SocketAddr::V4(a) => a,
            _ => unreachable!(),
        };
        let config = pki.server_config(1);
        std::thread::scope(|s| {
            let other = s.spawn(|| {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut stream = rustls::StreamOwned::new(
                    rustls::ServerConnection::new(config).unwrap(),
                    socket,
                );
                let preface = preface();
                stream.write_all(&preface).unwrap();
                stream.flush().unwrap();
                let mut received = vec![0; preface.len()];
                stream.read_exact(&mut received).unwrap();
                assert_eq!(received, preface);
                let mut length = [0; 4];
                stream.read_exact(&mut length).unwrap();
                let mut body = vec![0; u32::from_be_bytes(length) as usize];
                stream.read_exact(&mut body).unwrap();
                assert_eq!(body, b"released request");
                let mut response = match fault {
                    "oversize" => (MAX_PAYLOAD_BYTES as u32 + 1).to_be_bytes().to_vec(),
                    "truncated" => 3u32.to_be_bytes().to_vec(),
                    _ => 0u32.to_be_bytes().to_vec(),
                };
                if fault == "trailing" {
                    response.push(7);
                }
                stream.write_all(&response).unwrap();
                stream.flush().unwrap();
                if fault != "truncated" {
                    stream.conn.send_close_notify();
                    let _ = stream.flush();
                }
                let _ = stream.sock.shutdown(Shutdown::Both);
            });
            let stop = || false;
            let result = pki.pair(0, 1, SCOPE).connect(
                address,
                "peer.ekdys.test",
                b"released request",
                &Control::new(Instant::now(), &stop),
            );
            other.join().unwrap();
            assert_eq!(result.err(), Some("peer_exchange_unknown"), "{fault}");
        });
    }
    let (client, server) = exchange(&pki, b"recovered", b"recovered");
    assert!(client.is_ok() && server.is_ok());
}

#[test]
fn actual_cli_pair_uses_private_channel_and_requires_new_local_approval() {
    let pki = Pki::new();
    for length in [0, MAX_PAYLOAD_BYTES] {
        let first = vec![0x80; length];
        let second = vec![0xff; length];
        let mut server = Cli::new(&pki, 1, 0, local(0), true, &second);
        let address = server.approve();
        let mut client = Cli::new(&pki, 0, 1, address, false, &first);
        client.approve();
        let received = client.receive();
        let accepted = server.receive();
        let c = client.finish();
        let s = server.finish();
        assert_eq!(received, second);
        assert_eq!(accepted, first);
        assert!(c.status.success() && s.status.success());
        assert!(
            c.stdout.is_empty()
                && c.stderr.is_empty()
                && s.stdout.is_empty()
                && s.stderr.is_empty()
        );
    }
    let mut cancelled = Cli::new(&pki, 1, 0, local(0), true, b"never release");
    cancelled.approve();
    cancelled.channel.write_all(&[0]).unwrap();
    let output = cancelled.finish();
    assert!(!output.status.success());
    assert_eq!(output.stderr, b"peer_cancelled\n");
    assert!(output.stdout.is_empty());
    let mut rejected = Cli::new(&pki, 1, 0, local(0), true, b"not approved");
    let mut challenge = [0; 33];
    rejected.channel.read_exact(&mut challenge).unwrap();
    challenge[1] ^= 1;
    rejected.channel.write_all(&challenge[1..]).unwrap();
    let output = rejected.finish();
    assert_eq!(output.stderr, b"peer_approval_rejected\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ekdys-cli"))
        .args([
            "p2p",
            "listen",
            "127.0.0.1:0",
            &pki.pin(0),
            &hash(&pki.crls),
            SCOPE,
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.stderr, b"peer_channel_required\n");
    assert!(output.stdout.is_empty());
    let (client, server) = exchange(&pki, b"new approval", b"fresh");
    assert!(client.is_ok() && server.is_ok());
}

#[test]
fn cli_local_result_loss_is_unknown_and_never_retried() {
    let pki = Pki::new();
    let mut server = Cli::new(&pki, 1, 0, local(0), true, b"approved reply");
    let address = server.approve();
    server.channel.shutdown(Shutdown::Read).unwrap();
    let mut client = Cli::new(&pki, 0, 1, address, false, b"approved request");
    client.approve();
    assert_eq!(client.receive(), b"approved reply");
    let client = client.finish();
    let server = server.finish();
    assert!(client.status.success());
    assert_eq!(server.stderr, b"peer_exchange_unknown\n");
    assert!(server.stdout.is_empty());
}

fn preface() -> Vec<u8> {
    let mut bytes = b"EkdysPeer\x01".to_vec();
    bytes.push(SCOPE.len() as u8);
    bytes.extend_from_slice(SCOPE.as_bytes());
    bytes
}
fn local(port: u16) -> std::net::SocketAddrV4 {
    std::net::SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)
}

fn plugin_host() -> ekdys_core::Host {
    let mut host = ekdys_core::Host::new().unwrap();
    for id in ["dev.test.first", "dev.test.second"] {
        let manifest = serde_json::json!({"formatVersion":1,"name":id,"version":"0.1.1",
        "apiVersion":1,"target":"client","main":"plugin.js",
        "permissions":[
            {"capability":"client.peer.connect","scope":"self","purpose":"Exchange selected data","required":false},
            {"capability":"client.peer.listen","scope":"self","purpose":"Accept one selected peer","required":false}
        ]});
        host.install(ekdys_core::Manifest::parse(&manifest.to_string()).unwrap())
            .unwrap();
        host.enable(id).unwrap();
    }
    host
}
fn plugin_request(pki: &Pki, remote: usize, mode: &str, body: &[u8]) -> String {
    serde_json::json!({"peerVersion":1,"mode":mode,"peerSha256":pki.pin(remote),
        "scope":SCOPE,"payloadHex":ekdys_core::encoding::encode_hex(body)})
    .to_string()
}

fn connect_selection(pki: &Pki) -> Selection {
    Selection::connect(pki.pair(0, 1, SCOPE), local(1), "peer.ekdys.test").unwrap()
}

#[test]
fn plugin_approval_is_current_host_owned_and_never_inherited() {
    use ekdys_cli::host::peers::Pending;
    use ekdys_core::{Capability, Consent};
    let pki = Pki::new();
    let mut host = plugin_host();
    let mut other_host = plugin_host();
    let no = || false;
    let input = plugin_request(&pki, 1, "connect", b"not released");
    let pending = || {
        Pending::new(
            &host,
            "dev.test.first",
            &input,
            connect_selection(&pki),
            Instant::now(),
            &no,
        )
        .unwrap()
    };
    let details = pending();
    assert_eq!(details.details(&host).unwrap().plugin, "dev.test.first");
    assert_eq!(details.details(&host).unwrap().bytes, 12);
    assert_eq!(details.details(&other_host).err(), Some("stale_ticket"));
    assert_eq!(
        pending()
            .decide(&mut other_host, Consent::Allow)
            .err()
            .map(|_| "rejected"),
        Some("rejected")
    );
    let approved = pending().decide(&mut host, Consent::Allow).unwrap();
    // No grant was inserted, even for this same plugin, let alone its neighbour.
    assert!(
        host.begin_call("dev.test.first", Capability::PeerConnect)
            .is_err()
    );
    assert!(
        host.begin_call("dev.test.second", Capability::PeerConnect)
            .is_err()
    );
    host.disable("dev.test.first").unwrap();
    assert_eq!(
        approved
            .exchange(&host, |_| panic!("stale approval must not reach transport"))
            .err(),
        Some("stale_ticket")
    );
    host.enable("dev.test.first").unwrap();
    let p = Pending::new(
        &host,
        "dev.test.first",
        &input,
        connect_selection(&pki),
        Instant::now(),
        &no,
    )
    .unwrap();
    assert_eq!(
        p.decide(&mut host, Consent::Deny).err().map(|_| "denied"),
        Some("denied")
    );
    assert_eq!(
        Pending::new(
            &host,
            "dev.test.first",
            &input,
            connect_selection(&pki),
            Instant::now(),
            &no
        )
        .err()
        .map(|_| "denied"),
        Some("denied")
    );
    host.reset_consent("dev.test.first", Capability::PeerConnect)
        .unwrap();
    // Mismatched transport cannot even create an approvable request.
    for selection in [
        Selection::connect(pki.pair(0, 2, SCOPE), local(1), "peer.ekdys.test").unwrap(),
        Selection::connect(
            pki.pair(0, 1, "dev.test.other"),
            local(1),
            "peer.ekdys.test",
        )
        .unwrap(),
        Selection::listen(pki.pair(0, 1, SCOPE), local(0)).unwrap(),
    ] {
        assert_eq!(
            Pending::new(
                &host,
                "dev.test.first",
                &input,
                selection,
                Instant::now(),
                &no
            )
            .err(),
            Some("peer_selection_mismatch")
        );
    }
    for invalid in [
        input.replace("\"connect\"", "{\"connect\":null}"),
        input.replace("\"peerVersion\":1", "\"peerVersion\":1,\"approved\":true"),
        plugin_request(&pki, 1, "connect", &vec![0; 16385]),
    ] {
        assert_eq!(
            Pending::new(
                &host,
                "dev.test.first",
                &invalid,
                connect_selection(&pki),
                Instant::now(),
                &no
            )
            .err()
            .map(|_| "invalid"),
            Some("invalid")
        );
    }
    assert_eq!(
        Pending::new(
            &host,
            "dev.test.first",
            &input,
            connect_selection(&pki),
            Instant::now() - Duration::from_secs(16),
            &no
        )
        .err()
        .map(|_| "expired"),
        Some("expired")
    );
    // A general grant still does not suppress peer-specific consent.
    host.decide(
        "dev.test.first",
        Capability::PeerConnect,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    assert!(
        Pending::new(
            &host,
            "dev.test.first",
            &input,
            connect_selection(&pki),
            Instant::now(),
            &no
        )
        .is_ok()
    );
}

#[test]
fn approved_plugins_exchange_binary_then_cancel_and_recover() {
    use ekdys_cli::host::peers::Pending;
    use ekdys_core::Consent;
    let pki = Pki::new();
    for length in [0, MAX_PLUGIN_PEER_BYTES] {
        let sent = vec![0x80; length];
        let reply = vec![0xff; length];
        let (address_tx, address_rx) = std::sync::mpsc::sync_channel(1);
        let first = plugin_request(&pki, 1, "connect", &sent);
        let second = plugin_request(&pki, 0, "listen", &reply);
        let client = pki.pair(0, 1, SCOPE);
        let server = pki.pair(1, 0, SCOPE);
        std::thread::scope(|scope| {
            let remote = scope.spawn(|| {
                let no = || false;
                let mut host = plugin_host();
                Pending::new(
                    &host,
                    "dev.test.second",
                    &second,
                    Selection::listen(server, local(0)).unwrap(),
                    Instant::now(),
                    &no,
                )
                .unwrap()
                .decide(&mut host, Consent::Allow)
                .unwrap()
                .exchange(&host, |a| {
                    address_tx.send(a).unwrap();
                    Ok(())
                })
            });
            let no = || false;
            let mut host = plugin_host();
            let address = address_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let result = Pending::new(
                &host,
                "dev.test.first",
                &first,
                Selection::connect(client, address, "peer.ekdys.test").unwrap(),
                Instant::now(),
                &no,
            )
            .unwrap()
            .decide(&mut host, Consent::Allow)
            .unwrap()
            .exchange(&host, |_| Ok(()))
            .unwrap();
            let result: serde_json::Value = serde_json::from_str(&result).unwrap();
            let accepted: serde_json::Value =
                serde_json::from_str(&remote.join().unwrap().unwrap()).unwrap();
            assert_eq!(
                result["payloadHex"],
                ekdys_core::encoding::encode_hex(&reply)
            );
            assert_eq!(
                accepted["payloadHex"],
                ekdys_core::encoding::encode_hex(&sent)
            );
        });
    }
    let mut host = plugin_host();
    let cancelled = AtomicBool::new(false);
    let stop = || cancelled.load(Ordering::Acquire);
    let input = plugin_request(&pki, 0, "listen", b"never released");
    let p = Pending::new(
        &host,
        "dev.test.first",
        &input,
        Selection::listen(pki.pair(1, 0, SCOPE), local(0)).unwrap(),
        Instant::now(),
        &stop,
    )
    .unwrap()
    .decide(&mut host, Consent::Allow)
    .unwrap();
    let mut bound = None;
    assert_eq!(
        p.exchange(&host, |a| {
            bound = Some(a);
            cancelled.store(true, Ordering::Release);
            Ok(())
        })
        .err(),
        Some("peer_cancelled")
    );
    assert!(bound.is_some());
    let (a, b) = exchange(&pki, b"fresh", b"recovered");
    assert!(a.is_ok() && b.is_ok());
}

#[test]
fn approved_transport_uses_selected_name_and_crl_then_fresh_selection_recovers() {
    use ekdys_cli::host::peers::Pending;
    use ekdys_core::Consent;
    let pki = Pki::new();
    // Different exact bytes, same valid CRL. Metadata must follow this material,
    // not another CLI argument or the plugin's proposed request.
    let mut crls = pki.crls.clone();
    crls.push(b'\n');
    assert_ne!(hash(&crls), hash(&pki.crls));
    for (name, valid) in [("other.ekdys.test", false), ("peer.ekdys.test", true)] {
        let no = || false;
        let started = Instant::now();
        let control = Control::new(started, &no);
        let listener = Listener::bind(local(0), &control).unwrap();
        let address = listener.local_addr().unwrap();
        let selection =
            Selection::connect(pki.with_crls(0, 1, &crls).unwrap(), address, name).unwrap();
        let mut host = plugin_host();
        let input = plugin_request(&pki, 1, "connect", b"original release");
        let pending =
            Pending::new(&host, "dev.test.first", &input, selection, started, &no).unwrap();
        let details = pending.details(&host).unwrap();
        assert_eq!(details.address, address);
        assert_eq!(details.server_name, Some(name));
        assert_eq!(
            ekdys_core::encoding::encode_hex(details.crl_sha256),
            hash(&crls)
        );
        let approved = pending.decide(&mut host, Consent::Allow).unwrap();
        let server = pki.pair(1, 0, SCOPE);
        std::thread::scope(|scope| {
            let remote = scope.spawn(|| {
                let no = || false;
                listener.exchange(server, b"fresh reply", &Control::new(started, &no))
            });
            let result = approved.exchange(&host, |selected| {
                assert_eq!(selected, address);
                Ok(())
            });
            let received = remote.join().unwrap();
            if valid {
                let body: serde_json::Value = serde_json::from_str(&result.unwrap()).unwrap();
                assert_eq!(
                    body["payloadHex"],
                    ekdys_core::encoding::encode_hex(b"fresh reply")
                );
                assert_eq!(&**received.as_ref().unwrap(), b"original release");
            } else {
                assert_eq!(result.err(), Some("peer_tls_rejected"));
                assert!(received.is_err(), "wrong name must not deliver any body");
            }
        });
    }
}

fn worker() -> ekdys_executor::WorkerCommand {
    let path = std::path::Path::new(env!("CARGO_BIN_EXE_ekdys-cli"))
        .parent()
        .unwrap()
        .join("ekdys-worker");
    assert!(
        path.is_file(),
        "build the workspace worker before peer integration tests"
    );
    ekdys_executor::WorkerCommand::new(path)
}

// Deliberate CPU spins can run together, but must not consume the two
// interactive workers' wall-clock budget. Acquire before starting any clock or
// process. No state is protected, so a failing test cannot poison the next one.
static SPINNING_WORKERS: RwLock<()> = RwLock::new(());

fn spinning_worker() -> RwLockReadGuard<'static, ()> {
    SPINNING_WORKERS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

#[test]
fn isolated_async_worker_early_runtime_errors_never_reach_approval_and_fresh_call_recovers() {
    use ekdys_cli::host::plugins::{ClientPlugins, PeerCall};
    use ekdys_executor::ExecutionReport;
    let pki = Pki::new();
    let no = || false;
    let input = plugin_request(&pki, 1, "connect", b"synthetic");
    for (source, expected) in [
        ("throw new Error('synthetic');", "script_execution"),
        (
            "globalThis.handle = () => {while(true){}};",
            "deadline_exceeded",
        ),
    ] {
        let mut plugins = ClientPlugins::new().unwrap();
        plugins
            .install(client_package(CLIENT_MANIFEST, source))
            .unwrap();
        plugins.enable("dev.ekdys.peer").unwrap();
        let mut report = ExecutionReport::default();
        let _spin = (expected == "deadline_exceeded").then(spinning_worker);
        let result = plugins.exchange_peer(
            PeerCall {
                plugin: "dev.ekdys.peer",
                selection: connect_selection(&pki),
                input: &input,
                started: Instant::now(),
                cancelled: &no,
            },
            worker(),
            &mut report,
            |_| panic!("runtime error requested Host approval"),
            |_| panic!("runtime error opened a network endpoint"),
        );
        assert_eq!(result.err(), Some(expected));
        assert!(report.cleanup_finished_us.is_some());
        assert!(report.worker.is_some());
    }
    let mut endpoint = Cli::isolated(&pki, (1, 0), local(0), true, b"fresh");
    let address = endpoint.approve_plugin(&pki, 0, b"fresh");
    let mut sender = Cli::isolated(&pki, (0, 1), address, false, b"ok");
    sender.approve_plugin(&pki, 1, b"ok");
    assert_eq!(sender.receive_plugin()["payloadHex"], "6873657266");
    assert_eq!(endpoint.receive_plugin()["payloadHex"], "6b6f");
    for output in [sender.finish(), endpoint.finish()] {
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
}

#[test]
fn actual_isolated_async_plugin_resumes_after_host_tls_and_recovers_from_cancel() {
    let pki = Pki::new();
    let _pause_spins = SPINNING_WORKERS
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    let mut cancelled = Cli::isolated(&pki, (1, 0), local(0), true, b"cancel");
    cancelled.approve_plugin(&pki, 0, b"cancel");
    cancelled.channel.shutdown(Shutdown::Write).unwrap();
    let output = cancelled.finish();
    assert!(!output.status.success() && output.stdout.is_empty());
    for length in [0, MAX_PLUGIN_PEER_BYTES] {
        eprintln!("isolated TLS exchange, listen_bytes={length}");
        let body: Vec<u8> = (0..length).map(|n| (n % 251) as u8).collect();
        let mut server = Cli::isolated(&pki, (1, 0), local(0), true, &body);
        let address = server.approve_plugin(&pki, 0, &body);
        let mut client = Cli::isolated(&pki, (0, 1), address, false, b"abc");
        client.approve_plugin(&pki, 1, b"abc");
        let reversed: Vec<u8> = body.into_iter().rev().collect();
        assert_eq!(
            client.receive_plugin()["payloadHex"],
            ekdys_core::encoding::encode_hex(&reversed)
        );
        assert_eq!(server.receive_plugin()["payloadHex"], "636261");
        for output in [client.finish(), server.finish()] {
            assert!(output.status.success(), "{:?}", output.stderr);
            assert!(output.stdout.is_empty() && output.stderr.is_empty());
        }
    }
}

#[test]
fn completed_peer_exchange_retains_worker_failure_cause_and_never_replays_before_recovery() {
    use ekdys_cli::host::plugins::{ClientPlugins, PeerCall};
    use ekdys_core::Consent;
    use ekdys_executor::{ExecutionReport, InteractionStage};
    let pki = Pki::new();
    let no = || false;
    let mut report = ExecutionReport::default();
    for (continuation, cause) in [
        (
            "throw new Error('synthetic private exception');",
            Some("script_execution"),
        ),
        ("while(true){}", Some("deadline_exceeded")),
        ("return JSON.parse(reply);", None),
    ] {
        let mut plugins = ClientPlugins::new().unwrap();
        let source = format!(
            "globalThis.handle = async (input, exchange) => {{const reply = await exchange(JSON.stringify(input));{continuation}}};"
        );
        plugins
            .install(client_package(CLIENT_MANIFEST, &source))
            .unwrap();
        plugins.enable("dev.ekdys.peer").unwrap();
        let _spin = (cause == Some("deadline_exceeded")).then(spinning_worker);
        let started = Instant::now();
        let listener = Listener::bind(local(0), &Control::new(started, &no)).unwrap();
        let address = listener.local_addr().unwrap();
        let pairing = pki.pair(1, 0, SCOPE);
        let input = plugin_request(&pki, 1, "connect", b"one release");
        let approvals = std::cell::Cell::new(0);
        std::thread::scope(|scope| {
            let remote = scope.spawn(move || {
                let no = || false;
                listener.exchange(pairing, b"one reply", &Control::new(started, &no))
            });
            let result = plugins.exchange_peer(
                PeerCall {
                    plugin: "dev.ekdys.peer",
                    selection: Selection::connect(
                        pki.pair(0, 1, SCOPE),
                        address,
                        "peer.ekdys.test",
                    )
                    .unwrap(),
                    input: &input,
                    started,
                    cancelled: &no,
                },
                worker(),
                &mut report,
                |_| {
                    approvals.set(approvals.get() + 1);
                    Ok(Consent::Allow)
                },
                |selected| {
                    assert_eq!(selected, address);
                    Ok(())
                },
            );
            assert_eq!(&**remote.join().unwrap().as_ref().unwrap(), b"one release");
            assert_eq!(approvals.get(), 1);
            assert!(report.cleanup_finished_us.is_some() && report.worker.is_some());
            if let Some(cause) = cause {
                assert_eq!(result.err(), Some("peer_exchange_unknown"));
                let failure = report.interaction_failure.unwrap();
                assert_eq!(failure.cause.stage, InteractionStage::ResponseValidation);
                assert_eq!(failure.cause.code(), cause);
                assert!(failure.prior.is_none() && failure.worker.is_some());
                assert!(!serde_json::to_string(&failure).unwrap().contains("private"));
            } else {
                let value: serde_json::Value = serde_json::from_str(&result.unwrap()).unwrap();
                assert_eq!(
                    value["payloadHex"],
                    ekdys_core::encoding::encode_hex(b"one reply")
                );
                assert!(report.interaction_failure.is_none());
            }
        });
    }
}

#[test]
fn domain_reply_rechecks_local_authority_after_callback_and_recovers() {
    let pki = Pki::new();
    for revoke in [true, false] {
        let no = || false;
        let control = Control::new(Instant::now(), &no);
        let listener = Listener::bind(local(0), &control).unwrap();
        let address = listener.local_addr().unwrap();
        let client_pair = pki.pair(0, 1, SCOPE);
        let server_pair = pki.pair(1, 0, SCOPE);
        std::thread::scope(|scope| {
            let server = scope.spawn(move || {
                let active = std::cell::Cell::new(true);
                let checks = std::cell::Cell::new(0);
                let current = || {
                    checks.set(checks.get() + 1);
                    if active.get() {
                        Ok(())
                    } else {
                        Err("permission_denied")
                    }
                };
                let no = || false;
                let base = Control::new(Instant::now(), &no);
                let result = base.with_release(&current, |guarded| {
                    listener.respond(server_pair, guarded, |request| {
                        assert_eq!(request, b"bounded domain input");
                        active.set(!revoke);
                        Ok(zeroize::Zeroizing::new(b"sensitive domain reply".to_vec()))
                    })
                });
                assert_eq!(checks.get(), if revoke { 2 } else { 3 });
                result
            });
            let result = client_pair.connect(
                address,
                "peer.ekdys.test",
                b"bounded domain input",
                &control,
            );
            let remote = server.join().unwrap();
            if revoke {
                assert_eq!(remote, Err("peer_exchange_unknown"));
                assert_eq!(result, Err("peer_exchange_unknown"));
            } else {
                assert!(remote.is_ok());
                assert_eq!(&**result.as_ref().unwrap(), b"sensitive domain reply");
            }
        });
    }
}

#[test]
fn two_clis_run_local_events_and_extensions_without_a_server_then_cancel_and_recover() {
    let pki = Pki::new();
    let mut cancelled = Cli::event_endpoint(&pki, false, 1);
    cancelled.approve_events(&pki);
    cancelled.channel.shutdown(Shutdown::Write).unwrap();
    let output = cancelled.finish();
    assert!(!output.status.success() && output.stdout.is_empty());
    let mut endpoint = Cli::event_endpoint(&pki, true, 2);
    let address = endpoint.approve_events(&pki);
    for (id, revision) in [(1, 1), (2, 3)] {
        let raw=serde_json::json!({"version":1,"kind":"input","id":id,"revision":revision,"inputRevision":1,"action":"send","value":"synthetic local peer event"}).to_string();
        let mut sender = Cli::event_request(&pki, address, raw.as_bytes());
        sender.approve_event_request(&pki, raw.as_bytes());
        let result = sender.receive_plugin();
        let bytes = result["payloadHex"]
            .as_str()
            .unwrap()
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        let receipt: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(receipt["code"], "memory_accepted");
        assert_eq!(receipt["id"], id);
        assert_eq!(receipt["revision"], revision + 1);
        let output = sender.finish();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
    let summary = endpoint.event_summary();
    assert_eq!(summary["revision"], 5);
    assert_eq!(summary["extensionCommitted"], 2);
    assert_eq!(summary["requestFloor"], 2);
    let output = endpoint.finish();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
}
fn client_package(manifest: &str, source: &str) -> ekdys_package::Package {
    ekdys_package::Package::from_parts(manifest, source.into()).unwrap()
}
const CLIENT_MANIFEST: &str = include_str!("../../../tests/fixtures/plugins/peer-ts/plugin.json");
#[test]
fn isolated_async_preflight_refuses_ineligible_plugins_before_starting_a_worker() {
    use ekdys_cli::host::plugins::{ClientPlugins, PeerCall};
    use ekdys_core::Consent;
    use ekdys_executor::ExecutionReport;
    let pki = Pki::new();
    let no = || false;
    let input = plugin_request(&pki, 1, "connect", b"synthetic");
    for reason in [
        "plugin_disabled",
        "capability_undeclared",
        "policy_denied",
        "permission_denied",
    ] {
        let mut plugins = ClientPlugins::new().unwrap();
        let manifest = if reason == "capability_undeclared" {
            let mut value: serde_json::Value = serde_json::from_str(CLIENT_MANIFEST).unwrap();
            value["permissions"] = serde_json::json!([]);
            value.to_string()
        } else {
            CLIENT_MANIFEST.into()
        };
        plugins
            .install(client_package(
                &manifest,
                "globalThis.handle = () => {while(true){}};",
            ))
            .unwrap();
        if reason != "plugin_disabled" {
            plugins.enable("dev.ekdys.peer").unwrap();
        }
        if reason == "policy_denied" {
            plugins
                .restrict_capabilities(&[("dev.ekdys.peer", &[])])
                .unwrap();
        }
        let call = || PeerCall {
            plugin: "dev.ekdys.peer",
            selection: connect_selection(&pki),
            input: &input,
            started: Instant::now(),
            cancelled: &no,
        };
        if reason == "permission_denied" {
            let pending = plugins.bind_peer(call()).unwrap();
            assert_eq!(plugins.decide(pending, Consent::Deny).err(), Some(reason));
        }
        let mut report = ExecutionReport::default();
        let result = plugins.exchange_peer(
            call(),
            worker(),
            &mut report,
            |_| panic!("ineligible plugin reached approval"),
            |_| panic!("ineligible plugin created a network endpoint"),
        );
        assert_eq!(result.err(), Some(reason));
        assert!(report.spawn_started_us.is_none() && report.spawn_finished_us.is_none());
    }
}
#[test]
fn client_worker_faults_are_reaped_and_approval_cannot_cross_runtime_owners() {
    use ekdys_cli::host::plugins::{ClientPlugins, PeerCall};
    use ekdys_core::Consent;
    use ekdys_executor::ExecutionReport;
    let pki = Pki::new();
    let input = plugin_request(&pki, 1, "connect", b"synthetic");
    let mut plugins = ClientPlugins::new().unwrap();
    let mut report = ExecutionReport::default();
    assert_eq!(
        plugins.install(client_package(
            include_str!("../../../tests/fixtures/plugins/probe-js/plugin.json"),
            "globalThis.handle = input => input;"
        )),
        Err("client_package_required")
    );
    let no = || false;
    for cancel in [true, false] {
        plugins
            .install(client_package(
                CLIENT_MANIFEST,
                "globalThis.handle = () => {while(true){}};",
            ))
            .unwrap();
        plugins.enable("dev.ekdys.peer").unwrap();
        let spin = spinning_worker();
        let started = Instant::now();
        let stop = || cancel && started.elapsed() > Duration::from_millis(25);
        let error = plugins
            .request_peer(
                PeerCall {
                    plugin: "dev.ekdys.peer",
                    selection: connect_selection(&pki),
                    input: &input,
                    started,
                    cancelled: &stop,
                },
                worker(),
                &mut report,
            )
            .err();
        drop(spin);
        assert_eq!(
            error,
            Some(if cancel {
                "worker_cancelled"
            } else {
                "deadline_exceeded"
            })
        );
        assert!(report.spawn_finished_us.is_some() && report.cleanup_finished_us.is_some());
        plugins.uninstall("dev.ekdys.peer").unwrap();
        plugins
            .install(client_package(
                CLIENT_MANIFEST,
                "globalThis.handle = input => input;",
            ))
            .unwrap();
        plugins.enable("dev.ekdys.peer").unwrap();
        let pending = plugins
            .request_peer(
                PeerCall {
                    plugin: "dev.ekdys.peer",
                    selection: connect_selection(&pki),
                    input: &input,
                    started: Instant::now(),
                    cancelled: &no,
                },
                worker(),
                &mut report,
            )
            .unwrap();
        assert!(report.response_eof_us.is_some() && report.cleanup_finished_us.is_some());
        let mut other = ClientPlugins::new().unwrap();
        other
            .install(client_package(
                CLIENT_MANIFEST,
                "globalThis.handle = input => input;",
            ))
            .unwrap();
        other.enable("dev.ekdys.peer").unwrap();
        assert_eq!(
            other.decide(pending, Consent::Allow).err(),
            Some("stale_ticket")
        );
        plugins.uninstall("dev.ekdys.peer").unwrap();
    }
}
#[test]
fn client_package_worker_lifecycle_refuses_stale_wrong_mode_and_missing_authority_then_recovers() {
    use ekdys_cli::host::{
        peers::Mode,
        plugins::{ClientPlugins, PeerCall},
    };
    use ekdys_core::{Capability, Consent};
    use ekdys_executor::ExecutionReport;
    let pki = Pki::new();
    let no = || false;
    let input = plugin_request(&pki, 1, "connect", b"bounded proposal");
    let mut plugins = ClientPlugins::new().unwrap();
    let mut report = ExecutionReport::default();
    let invoke = |plugins: &ClientPlugins, mode, report: &mut ExecutionReport| {
        plugins.request_peer(
            PeerCall {
                plugin: "dev.ekdys.peer",
                selection: match mode {
                    Mode::Connect => connect_selection(&pki),
                    Mode::Listen => Selection::listen(pki.pair(0, 1, SCOPE), local(0)).unwrap(),
                },
                input: &input,
                started: Instant::now(),
                cancelled: &no,
            },
            worker(),
            report,
        )
    };
    assert_eq!(
        invoke(&plugins, Mode::Connect, &mut report).err(),
        Some("plugin_missing")
    );
    assert!(report.spawn_started_us.is_none());
    let source = "globalThis.handle = input => input;";
    plugins
        .install(client_package(CLIENT_MANIFEST, source))
        .unwrap();
    assert_eq!(
        invoke(&plugins, Mode::Connect, &mut report).err(),
        Some("plugin_disabled")
    );
    assert!(report.spawn_started_us.is_none());
    plugins.enable("dev.ekdys.peer").unwrap();
    let pending = invoke(&plugins, Mode::Connect, &mut report).unwrap();
    assert!(report.response_eof_us.is_some() && report.cleanup_finished_us.is_some());
    assert_eq!(pending.details(plugins.host()).unwrap().bytes, 16);
    plugins.disable("dev.ekdys.peer").unwrap();
    assert_eq!(
        plugins.decide(pending, Consent::Allow).err(),
        Some("stale_ticket")
    );
    plugins.enable("dev.ekdys.peer").unwrap();
    let pending = invoke(&plugins, Mode::Connect, &mut report).unwrap();
    assert_eq!(
        plugins.decide(pending, Consent::Deny).err(),
        Some("permission_denied")
    );
    assert_eq!(
        invoke(&plugins, Mode::Connect, &mut report).err(),
        Some("permission_denied")
    );
    assert!(report.spawn_started_us.is_none());
    plugins
        .reset_consent("dev.ekdys.peer", Capability::PeerConnect)
        .unwrap();
    assert_eq!(
        invoke(&plugins, Mode::Listen, &mut report).err(),
        Some("peer_selection_mismatch")
    );
    assert!(report.cleanup_finished_us.is_some());
    let pending = invoke(&plugins, Mode::Connect, &mut report).unwrap();
    plugins.uninstall("dev.ekdys.peer").unwrap();
    plugins
        .install(client_package(
            CLIENT_MANIFEST,
            "globalThis.handle = input => ({...input,payloadHex:'ff'});",
        ))
        .unwrap();
    plugins.enable("dev.ekdys.peer").unwrap();
    assert_eq!(
        plugins.decide(pending, Consent::Allow).err(),
        Some("stale_ticket")
    );
    let pending = invoke(&plugins, Mode::Connect, &mut report).unwrap();
    assert_eq!(pending.details(plugins.host()).unwrap().bytes, 1);
    plugins
        .restrict_capabilities(&[("dev.ekdys.peer", &[])])
        .unwrap();
    assert_eq!(
        plugins.decide(pending, Consent::Allow).err(),
        Some("stale_ticket")
    );
    assert_eq!(
        invoke(&plugins, Mode::Connect, &mut report).err(),
        Some("policy_denied")
    );
    assert!(report.spawn_started_us.is_none());
    assert_eq!(
        plugins
            .restrict_capabilities(&[(
                "dev.ekdys.peer",
                &[Capability::PeerConnect, Capability::PeerListen],
            )])
            .err(),
        Some("authorization_update_not_restrictive")
    );
    plugins.uninstall("dev.ekdys.peer").unwrap();
    plugins
        .install(client_package(CLIENT_MANIFEST, source))
        .unwrap();
    plugins.enable("dev.ekdys.peer").unwrap();
    assert!(invoke(&plugins, Mode::Connect, &mut report).is_ok());
    plugins.uninstall("dev.ekdys.peer").unwrap();
    plugins
        .install(client_package(
            CLIENT_MANIFEST,
            "globalThis.handle = () => {throw Error('synthetic private detail')};",
        ))
        .unwrap();
    plugins.enable("dev.ekdys.peer").unwrap();
    let error = invoke(&plugins, Mode::Connect, &mut report).err().unwrap();
    assert!(!error.contains("private"));
    assert!(report.cleanup_finished_us.is_some());
    plugins.uninstall("dev.ekdys.peer").unwrap();
    plugins
        .install(client_package(CLIENT_MANIFEST, source))
        .unwrap();
    plugins.enable("dev.ekdys.peer").unwrap();
    assert!(invoke(&plugins, Mode::Connect, &mut report).is_ok());
    let cancelled = || true;
    assert_eq!(
        plugins
            .request_peer(
                PeerCall {
                    plugin: "dev.ekdys.peer",
                    selection: connect_selection(&pki),
                    input: &input,
                    started: Instant::now(),
                    cancelled: &cancelled
                },
                worker(),
                &mut report
            )
            .err(),
        Some("peer_cancelled")
    );
    assert!(report.spawn_started_us.is_none());
    assert_eq!(
        plugins
            .request_peer(
                PeerCall {
                    plugin: "dev.ekdys.peer",
                    selection: connect_selection(&pki),
                    input: &input,
                    started: Instant::now() - Duration::from_secs(16),
                    cancelled: &no
                },
                worker(),
                &mut report
            )
            .err(),
        Some("peer_deadline_exceeded")
    );
    assert!(report.spawn_started_us.is_none());
}

#[test]
fn actual_cli_client_plugins_use_sdk_worker_then_exact_local_consent_before_tls() {
    let pki = Pki::new();
    for length in [0, MAX_PLUGIN_PEER_BYTES] {
        let first = vec![0x80; length];
        let second = vec![0xff; length];
        let mut server = Cli::plugin(&pki, 1, 0, local(0), true, &second);
        let address = server.approve_plugin(&pki, 0, &second);
        let mut client = Cli::plugin(&pki, 0, 1, address, false, &first);
        client.approve_plugin(&pki, 1, &first);
        let response = client.receive_plugin();
        let request = server.receive_plugin();
        assert_eq!(
            response["payloadHex"],
            ekdys_core::encoding::encode_hex(&second)
        );
        assert_eq!(
            request["payloadHex"],
            ekdys_core::encoding::encode_hex(&first)
        );
        assert_eq!(response["peerSha256"], pki.pin(1));
        assert_eq!(request["peerSha256"], pki.pin(0));
        for output in [client.finish(), server.finish()] {
            assert!(output.status.success(), "{:?}", output.stderr);
            assert!(output.stdout.is_empty() && output.stderr.is_empty());
        }
    }
    let mut server = Cli::plugin(&pki, 1, 0, local(0), true, b"cancelled");
    server.approve_plugin(&pki, 0, b"cancelled");
    server.channel.write_all(&[0]).unwrap();
    let output = server.finish();
    assert_eq!(output.stderr, b"peer_cancelled\n");
    // An invalid local choice never binds the independently selected port.
    let reservation = TcpListener::bind(local(0)).unwrap();
    let address = match reservation.local_addr().unwrap() {
        std::net::SocketAddr::V4(a) => a,
        _ => unreachable!(),
    };
    drop(reservation);
    let mut rejected = Cli::plugin(&pki, 1, 0, address, true, b"not approved");
    let mut header = [0; 5];
    rejected.channel.read_exact(&mut header).unwrap();
    assert_eq!(header[0], 4);
    let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
    assert!(length <= 4096);
    let mut proposal = vec![0; length + 32];
    rejected.channel.read_exact(&mut proposal).unwrap();
    drop(TcpListener::bind(address).unwrap());
    proposal[length] ^= 1;
    rejected.channel.write_all(&proposal[length..]).unwrap();
    let output = rejected.finish();
    assert!(!output.status.success() && output.stdout.is_empty());
    assert_eq!(output.stderr, b"peer_approval_rejected\n");
    let (a, b) = exchange(&pki, b"new", b"valid");
    assert!(a.is_ok() && b.is_ok());
}
