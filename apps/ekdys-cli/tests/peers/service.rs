//! Actual loopback admission, domain effects, cancellation and fresh recovery.
use super::*;
use ekdys_peer::{AdmissionStats, Service};
use std::{cell::Cell, net::TcpStream};
use zeroize::Zeroizing;

fn reconciled(stats: AdmissionStats, accepted: usize, dispatched: usize) {
    assert_eq!(stats.accepted, accepted);
    assert_eq!(stats.dispatched, dispatched);
    assert_eq!(stats.pending, 0);
    assert_eq!(stats.accepted, stats.dispatched + stats.rejected);
    assert!(stats.pending_peak <= Service::MAX_PENDING);
}

// EOF/reset is a protocol-independent barrier: the service has rejected this
// socket. A timing sleep would not prove that the invalid input was processed.
fn plaintext(address: std::net::SocketAddrV4) {
    let mut socket = TcpStream::connect(address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket.write_all(b"GET / HTTP/1.0\r\n\r\n").unwrap();
    let mut alert = [0; 32];
    let mut received = 0;
    loop {
        assert!(
            received < alert.len(),
            "plaintext received more than a TLS alert"
        );
        match socket.read(&mut alert[received..]) {
            Ok(0) => break,
            Ok(count) => received += count,
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => break,
            result => panic!("plaintext admission was not closed: {result:?}"),
        }
    }
    if received != 0 {
        assert_eq!(received, 7);
        assert_eq!(&alert[..6], &[21, 3, 3, 0, 2, 2]);
    }
}

#[test]
fn cli_event_service_rejects_noise_and_preserves_original_engine_and_extensions() {
    let pki = Pki::new();
    let mut endpoint = Cli::event_endpoint(&pki, true, 1);
    let address = endpoint.approve_events(&pki);
    let silent: Vec<_> = (0..3)
        .map(|_| TcpStream::connect(address).unwrap())
        .collect();
    plaintext(address);
    let stop = || false;
    let control = Control::new(Instant::now(), &stop);
    let wrong = pki.pair(2, 1, ekdys_peer::events::SCOPE).connect(
        address,
        "peer.ekdys.test",
        b"not a domain request",
        &control,
    );
    assert!(
        matches!(
            wrong,
            Err("peer_tls_rejected" | "peer_transport_failed" | "peer_exchange_unknown")
        ),
        "{wrong:?}"
    );
    let wrong = pki.pair(0, 1, SCOPE).connect(
        address,
        "peer.ekdys.test",
        b"not a domain request",
        &control,
    );
    assert_eq!(wrong.err(), Some("peer_scope_mismatch"));
    let raw = serde_json::json!({"version":1,"kind":"input","id":1,"revision":1,"inputRevision":1,"action":"send","value":"synthetic admitted event"}).to_string();
    let mut sender = Cli::event_request(&pki, address, raw.as_bytes());
    sender.approve_event_request(&pki, raw.as_bytes());
    let result = sender.receive_plugin();
    assert!(
        result["payloadHex"]
            .as_str()
            .unwrap()
            .contains("6d656d6f72795f6163636570746564")
    );
    let output = sender.finish();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    let summary = endpoint.event_summary();
    assert_eq!(summary["revision"], 3);
    assert_eq!(summary["requestFloor"], 1);
    assert_eq!(summary["extensionCommitted"], 1);
    assert_eq!(summary["admission"]["accepted"], 7);
    assert_eq!(summary["admission"]["dispatched"], 1);
    assert_eq!(summary["admission"]["rejected"], 6);
    assert_eq!(summary["admission"]["pending"], 0);
    assert_eq!(summary["admission"]["pendingPeak"], 4);
    let output = endpoint.finish();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    for mut socket in silent {
        socket
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        assert_eq!(socket.read(&mut [0; 1]).unwrap(), 0);
    }
    // Successful process exit plus EOF on its pending sockets establishes
    // teardown; the released ephemeral address is free for parallel tests.
}

#[test]
fn service_total_admission_budget_exhausts_without_dispatch_and_fresh_service_recovers() {
    let pki = Pki::new();
    let stop = || false;
    let control = Control::new(Instant::now(), &stop);
    let listener = Listener::bind(local(0), &control).unwrap();
    let address = listener.local_addr().unwrap();
    let pairing = pki.pair(1, 0, SCOPE);
    std::thread::scope(|scope| {
        let server = scope.spawn(move || {
            let stop = || false;
            let control = Control::new(Instant::now(), &stop);
            let mut service = Service::new(listener, pairing, &control);
            service
                .respond(&control, |request| {
                    assert_eq!(request, b"one approved request");
                    Ok(Zeroizing::new(b"one approved reply".to_vec()))
                })
                .unwrap();
            let result = service.respond(&control, |_| panic!("unauthenticated dispatch"));
            service.close().unwrap();
            assert_eq!(result, Err("peer_admission_exhausted"));
            reconciled(service.stats(), Service::MAX_ACCEPTED, 1);
            // An ephemeral address may already belong to another parallel
            // test after close. Observe this owner, not the released address.
            assert_eq!(
                service.respond(&control, |_| panic!("closed service dispatched")),
                Err("peer_service_closed")
            );
            reconciled(service.stats(), Service::MAX_ACCEPTED, 1);
        });
        let result = pki
            .pair(0, 1, SCOPE)
            .connect(
                address,
                "peer.ekdys.test",
                b"one approved request",
                &control,
            )
            .unwrap();
        assert_eq!(&**result, b"one approved reply");
        for _ in 1..Service::MAX_ACCEPTED {
            plaintext(address);
        }
        server.join().unwrap();
    });
    let (client, server) = exchange(&pki, b"fresh request", b"fresh reply");
    assert!(client.is_ok() && server.is_ok());
}

#[test]
fn service_full_silent_pool_expires_then_admits_queued_approved_peer() {
    let pki = Pki::new();
    let stop = || false;
    let control = Control::new(Instant::now(), &stop);
    let listener = Listener::bind(local(0), &control).unwrap();
    let address = listener.local_addr().unwrap();
    let pairing = pki.pair(1, 0, SCOPE);
    let silent: Vec<_> = (0..Service::MAX_PENDING)
        .map(|_| TcpStream::connect(address).unwrap())
        .collect();
    std::thread::scope(|scope| {
        let server = scope.spawn(move || {
            let stop = || false;
            let control = Control::new(Instant::now(), &stop);
            let mut service = Service::new(listener, pairing, &control);
            let mut calls = 0;
            service
                .respond(&control, |body| {
                    calls += 1;
                    assert_eq!(body, b"after silent pool");
                    Ok(Zeroizing::new(b"approved reply".to_vec()))
                })
                .unwrap();
            service.close().unwrap();
            assert_eq!(calls, 1);
            reconciled(service.stats(), Service::MAX_PENDING + 1, 1);
            assert_eq!(service.stats().pending_peak, Service::MAX_PENDING);
        });
        let started = Instant::now();
        let result = pki
            .pair(0, 1, SCOPE)
            .connect(address, "peer.ekdys.test", b"after silent pool", &control)
            .unwrap();
        assert_eq!(&**result, b"approved reply");
        assert!(started.elapsed() >= Service::CONNECTION_TIMEOUT);
        server.join().unwrap();
    });
    drop(silent);
}

#[test]
fn service_large_fragmented_tls_handshake_keeps_admission_bounded_and_delivers_once() {
    use rustls::{
        ClientConfig, ClientConnection, RootCertStore, StreamOwned,
        client::WebPkiServerVerifier,
        pki_types::{CertificateDer, CertificateRevocationListDer, PrivateKeyDer, pem::PemObject},
    };
    let pki = Pki::new();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(&pki.root).unwrap())
        .unwrap();
    let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .with_crls(
            CertificateRevocationListDer::pem_slice_iter(&pki.crls)
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
        )
        .enforce_revocation_expiration()
        .build()
        .unwrap();
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_webpki_verifier(verifier)
        .with_client_auth_cert(
            vec![CertificateDer::from_pem_slice(pki.chain(0)).unwrap()],
            PrivateKeyDer::from_pem_slice(&pki.key(0)).unwrap(),
        )
        .unwrap();
    // A valid >32KiB ClientHello forces several bounded server read turns.
    config.alpn_protocols = vec![b"ekdys-peer/1".to_vec()];
    config.alpn_protocols.extend((0..160).map(|n| vec![n; 255]));
    let stop = || false;
    let control = Control::new(Instant::now(), &stop);
    let listener = Listener::bind(local(0), &control).unwrap();
    let address = listener.local_addr().unwrap();
    let pairing = pki.pair(1, 0, SCOPE);
    std::thread::scope(|scope| {
        let server = scope.spawn(move || {
            let stop = || false;
            let control = Control::new(Instant::now(), &stop);
            let mut service = Service::new(listener, pairing, &control);
            service
                .respond(&control, |body| {
                    assert_eq!(body, b"fragmented request");
                    Ok(Zeroizing::new(b"one reply".to_vec()))
                })
                .unwrap();
            service.close().unwrap();
            reconciled(service.stats(), 1, 1);
        });
        let socket = TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let connection =
            ClientConnection::new(Arc::new(config), "peer.ekdys.test".try_into().unwrap()).unwrap();
        let mut stream = StreamOwned::new(connection, socket);
        let mut preface = b"EkdysPeer\x01".to_vec();
        preface.push(SCOPE.len() as u8);
        preface.extend_from_slice(SCOPE.as_bytes());
        stream.write_all(&preface).unwrap();
        stream.flush().unwrap();
        let mut remote = vec![0; preface.len()];
        stream.read_exact(&mut remote).unwrap();
        assert_eq!(remote, preface);
        stream
            .write_all(&(b"fragmented request".len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(b"fragmented request").unwrap();
        stream.flush().unwrap();
        let mut length = [0; 4];
        stream.read_exact(&mut length).unwrap();
        assert_eq!(u32::from_be_bytes(length), 9);
        let mut body = [0; 9];
        stream.read_exact(&mut body).unwrap();
        assert_eq!(&body, b"one reply");
        stream.conn.send_close_notify();
        stream.flush().unwrap();
        assert_eq!(stream.read(&mut [0; 1]).unwrap(), 0);
        server.join().unwrap();
    });
}

#[test]
fn service_retains_parent_deadline_and_cancellation_with_a_new_call_control() {
    let pki = Pki::new();
    for cancel in [false, true] {
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = || false;
        let control = Control::new(Instant::now(), &stop);
        let listener = Listener::bind(local(0), &control).unwrap();
        let address = listener.local_addr().unwrap();
        let pairing = pki.pair(1, 0, SCOPE);
        let observe = cancelled.clone();
        std::thread::scope(|scope| {
            let server = scope.spawn(move || {
                let stop = || observe.load(Ordering::Acquire);
                let started = Instant::now();
                let parent =
                    Control::new(started, &stop).with_deadline(started + Duration::from_secs(2));
                let mut service = Service::new(listener, pairing, &parent);
                // The new call deliberately has a later deadline and no cancel.
                let never = || false;
                let new = Control::new(Instant::now(), &never);
                let result = service.respond(&new, |_| panic!("silent domain dispatch"));
                service.close().unwrap();
                assert_eq!(
                    result,
                    Err(if cancel {
                        "peer_cancelled"
                    } else {
                        "peer_deadline_exceeded"
                    })
                );
                assert!(started.elapsed() < Duration::from_secs(5));
                reconciled(service.stats(), 2, 0);
            });
            let silent = TcpStream::connect(address).unwrap();
            plaintext(address); // Confirms both sockets have entered admission.
            if cancel {
                cancelled.store(true, Ordering::Release);
            }
            server.join().unwrap();
            drop(silent);
        });
    }
}

#[test]
fn service_local_guard_failure_is_sticky_and_post_dispatch_failure_is_unknown() {
    let pki = Pki::new();
    for after in [false, true] {
        let stop = || false;
        let control = Control::new(Instant::now(), &stop);
        let listener = Listener::bind(local(0), &control).unwrap();
        let address = listener.local_addr().unwrap();
        let pairing = pki.pair(1, 0, SCOPE);
        std::thread::scope(|scope| {
            let server = scope.spawn(move || {
                let stop = || false;
                let control = Control::new(Instant::now(), &stop);
                let mut service = Service::new(listener, pairing, &control);
                let checks = Cell::new(0);
                let release = || {
                    checks.set(checks.get() + 1);
                    if checks.get() == if after { 3 } else { 2 } {
                        Err("synthetic_local_revoked")
                    } else {
                        Ok(())
                    }
                };
                let mut calls = 0;
                let result = control.with_release(&release, |guarded| {
                    service.respond(guarded, |_| {
                        calls += 1;
                        Ok(Zeroizing::new(b"sensitive reply".to_vec()))
                    })
                });
                assert_eq!(
                    result,
                    Err(if after {
                        "peer_exchange_unknown"
                    } else {
                        "synthetic_local_revoked"
                    })
                );
                assert_eq!(calls, usize::from(after));
                service.close().unwrap();
                reconciled(service.stats(), 1, usize::from(after));
            });
            let result = pki.pair(0, 1, SCOPE).connect(
                address,
                "peer.ekdys.test",
                b"approved request",
                &control,
            );
            assert_eq!(result.err(), Some("peer_exchange_unknown"));
            server.join().unwrap();
        });
    }
    let (client, server) = exchange(&pki, b"fresh authority", b"fresh response");
    assert!(client.is_ok() && server.is_ok());
}

#[test]
fn supervised_service_separates_idle_lifetime_from_each_request_and_never_replays() {
    let pki = Pki::new();
    let stop = || false;
    let setup = Control::new(Instant::now(), &stop);
    let listener = Listener::bind(local(0), &setup).unwrap();
    let address = listener.local_addr().unwrap();
    let pairing = pki.pair(1, 0, SCOPE);
    let lifetime = Instant::now() + Duration::from_secs(45);
    let (ready, started) = std::sync::mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        let server = scope.spawn(move || {
            let mut service = Service::supervised(listener, pairing, lifetime, &stop).unwrap();
            ready.send(()).unwrap();
            let mut calls = 0;
            service
                .respond_next(64, |request, control| {
                    calls += 1;
                    assert_eq!(request, b"after idle");
                    let remaining = control.deadline().saturating_duration_since(Instant::now());
                    assert!(remaining <= Duration::from_secs(15));
                    assert!(remaining > Service::CONNECTION_TIMEOUT);
                    assert!(control.deadline() <= lifetime);
                    control.check()?;
                    Ok(Zeroizing::new(b"approved reply".to_vec()))
                })
                .unwrap();
            let failed = service.respond_next(64, |_, _| {
                calls += 1;
                Err("synthetic_domain_failure")
            });
            assert_eq!(failed, Err("peer_exchange_unknown"));
            service.close().unwrap();
            assert_eq!(calls, 2);
            reconciled(service.stats(), 3, 2);
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        // Human input may arrive after the original single-exchange budget.
        std::thread::sleep(Duration::from_secs(16));
        plaintext(address);
        let control = Control::new(Instant::now(), &stop);
        let result = pki
            .pair(0, 1, SCOPE)
            .connect(address, "peer.ekdys.test", b"after idle", &control)
            .unwrap();
        assert_eq!(&**result, b"approved reply");
        assert_eq!(
            pki.pair(0, 1, SCOPE)
                .connect(address, "peer.ekdys.test", b"one domain failure", &control,)
                .err(),
            Some("peer_exchange_unknown")
        );
        server.join().unwrap();
    });
    let (client, server) = exchange(&pki, b"fresh request", b"fresh reply");
    assert_eq!(&**client.unwrap(), b"fresh reply");
    assert_eq!(&**server.unwrap(), b"fresh request");
}
