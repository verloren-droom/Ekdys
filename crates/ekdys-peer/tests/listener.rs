//! Real TLS acceptance, bounded admission, cancellation and fresh-owner recovery.
#[path = "../../../tests/support/peer_pki.rs"]
mod pki;

use ekdys_peer::{
    Control, FileContent, FileTransfer, FileTransfers, Listener, PasswordClient, PasswordServer,
    Revocations, Service,
    admission::{Admission, Rules},
    events,
};
use std::{
    io::{Cursor, Read, Write},
    net::{Ipv4Addr, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[test]
fn standalone_listener_exchanges_authenticated_bytes_then_releases_its_endpoint() {
    let pki = pki::Pki::new();
    let running = || false;
    let control = Control::new(Instant::now(), &running);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control).unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::scope(|scope| {
        let server = scope.spawn(|| {
            let running = || false;
            let control = Control::new(Instant::now(), &running);
            listener.exchange(pki.pair(0, 1, pki::SCOPE), b"response", &control)
        });
        let received = pki
            .pair(1, 0, pki::SCOPE)
            .connect(address, "peer.ekdys.test", b"request", &control)
            .unwrap();
        assert_eq!(&*received, b"response");
        assert_eq!(&*server.join().unwrap().unwrap(), b"request");
    });
    assert!(TcpStream::connect(address).is_err());
}

#[test]
fn service_rejects_wrong_identity_and_malformed_tls_while_valid_events_continue() {
    let pki = pki::Pki::new();
    let running = || false;
    let control = Control::new(Instant::now(), &running);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control).unwrap();
    let address = listener.local_addr().unwrap();
    let silent = TcpStream::connect(address).unwrap();
    let mut malformed = TcpStream::connect(address).unwrap();
    malformed.write_all(b"invalid TLS record").unwrap();
    std::thread::scope(|scope| {
        let server = scope.spawn(|| {
            let running = || false;
            let control = Control::new(Instant::now(), &running);
            let mut service = Service::new(listener, pki.pair(0, 1, events::SCOPE), &control);
            let mut calls = 0;
            for expected in 0..8 {
                events::respond(
                    &mut service,
                    ekdys_core::events::Access::ServerAndPeer,
                    &control,
                    &|| Ok(()),
                    |raw, _, current| {
                        current()?;
                        assert_eq!(raw, expected.to_string());
                        calls += 1;
                        Ok(serde_json::json!({"accepted": expected}))
                    },
                )
                .unwrap();
            }
            assert_eq!(calls, 8);
            service.close().unwrap();
            let stats = service.stats();
            assert_eq!(stats.dispatched, 8);
            assert!(stats.rejected >= 3);
            assert_eq!(stats.accepted, stats.dispatched + stats.rejected);
            assert_eq!(stats.pending, 0);
            assert!(stats.pending_peak <= Service::MAX_PENDING);
        });
        assert!(
            pki.pair(2, 0, events::SCOPE)
                .connect(address, "peer.ekdys.test", b"wrong identity", &control)
                .is_err()
        );
        for request in 0..8 {
            let result = pki
                .pair(1, 0, events::SCOPE)
                .connect(
                    address,
                    "peer.ekdys.test",
                    request.to_string().as_bytes(),
                    &control,
                )
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&result).unwrap()["accepted"],
                request
            );
        }
        server.join().unwrap();
    });
    drop((silent, malformed));
}

#[test]
fn nested_event_checks_observe_service_revocation_at_commit() {
    let pki = pki::Pki::new();
    let control = Control::new(Instant::now(), &|| false);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control).unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::scope(|scope| {
        let owner = scope.spawn(|| {
            let allowed = std::cell::Cell::new(true);
            let authority = || allowed.get().then_some(()).ok_or("service_revoked");
            let control = Control::new(Instant::now(), &|| false);
            control.with_release(&authority, |parent| {
                let mut service = Service::new(listener, pki.pair(0, 1, events::SCOPE), parent);
                for revoke in [true, false] {
                    allowed.set(true);
                    let mut committed = false;
                    let result = events::respond(
                        &mut service,
                        ekdys_core::events::Access::ServerAndPeer,
                        &control,
                        &|| Ok(()),
                        |_, _, check| {
                            allowed.set(!revoke);
                            check()?;
                            committed = true;
                            Ok(serde_json::Value::Null)
                        },
                    );
                    assert_eq!(committed, !revoke);
                    assert_eq!(
                        result,
                        if revoke {
                            Err("peer_exchange_unknown")
                        } else {
                            Ok(())
                        }
                    );
                }
                service.close().unwrap();
            });
        });
        let send = || {
            pki.pair(1, 0, events::SCOPE)
                .connect(address, "peer.ekdys.test", b"request", &control)
        };
        assert_eq!(send().unwrap_err(), "peer_exchange_unknown");
        assert_eq!(&*send().unwrap(), b"null");
        owner.join().unwrap();
    });
}

#[test]
fn supervisor_wakeup_preserves_the_pending_connection_until_its_handshake_deadline() {
    let pki = pki::Pki::new();
    let control = Control::new(Instant::now(), &|| false);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control).unwrap();
    let _peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let mut service = Service::new(listener, pki.pair(0, 1, pki::SCOPE), &control);
    for _ in 0..2 {
        service.set_conversation_wakeup(Some(Instant::now() + Duration::from_millis(100)));
        assert_eq!(
            service.converse_next::<()>(64, |_, _| panic!("incomplete handshake")),
            Err("peer_service_wakeup")
        );
        assert_eq!(service.stats().pending, 1);
        assert_eq!(service.stats().rejected, 0);
    }
    service.close().unwrap();
    assert_eq!(service.stats().pending, 0);
    assert_eq!(service.stats().rejected, 1);
}

#[test]
fn initiator_rechecks_its_outer_authority_before_returning_reply_bytes() {
    let pki = pki::Pki::new();
    let control = Control::new(Instant::now(), &|| false);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control).unwrap();
    let address = listener.local_addr().unwrap();
    let revoked = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let owner = scope.spawn(|| {
            let control = Control::new(Instant::now(), &|| false);
            listener
                .respond(pki.pair(0, 1, pki::SCOPE), &control, |_| {
                    revoked.store(true, Ordering::Release);
                    Ok(Zeroizing::new(b"approved reply".to_vec()))
                })
                .unwrap();
        });
        let authority = || {
            (!revoked.load(Ordering::Acquire))
                .then_some(())
                .ok_or("revoked")
        };
        let result = control.with_release(&authority, |parent| {
            parent.with_release(&|| Ok(()), |child| {
                pki.pair(1, 0, pki::SCOPE)
                    .connect(address, "peer.ekdys.test", b"request", child)
            })
        });
        assert_eq!(result.unwrap_err(), "peer_exchange_unknown");
        owner.join().unwrap();
    });
}

#[test]
fn full_pending_pool_obeys_original_deadline_and_releases_every_admission_permit() {
    let pki = pki::Pki::new();
    let running = || false;
    let control = Control::new(Instant::now(), &running);
    let admission = Admission::fixed(Rules {
        max_connections: Some(4),
        max_per_ip: 4,
        ..Rules::default()
    })
    .unwrap();
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control)
        .unwrap()
        .with_admission(admission.clone());
    let address = listener.local_addr().unwrap();
    let peers: Vec<_> = (0..Service::MAX_PENDING)
        .map(|_| TcpStream::connect(address).unwrap())
        .collect();
    let start = Instant::now();
    let control = control.with_deadline(start + Duration::from_millis(200));
    let mut service = Service::new(listener, pki.pair(0, 1, pki::SCOPE), &control);
    let result = service.respond_next(64, |_, _| panic!("unaccepted TLS reached domain work"));
    assert_eq!(result, Err("peer_deadline_exceeded"));
    assert!(start.elapsed() < Duration::from_millis(750));
    assert_eq!(service.stats().pending_peak, Service::MAX_PENDING);
    assert_eq!(
        admission.acquire(Ipv4Addr::LOCALHOST).err(),
        Some(ekdys_peer::admission::Rejection::Capacity)
    );
    service.close().unwrap();
    assert_eq!(service.stats().pending, 0);
    let permits: Vec<_> = (0..Service::MAX_PENDING)
        .map(|_| admission.acquire(Ipv4Addr::LOCALHOST).unwrap())
        .collect();
    for mut peer in peers {
        peer.set_read_timeout(Some(Duration::from_millis(750)))
            .unwrap();
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
    }
    drop(permits);
}

#[test]
fn idle_listener_cancellation_closes_then_a_new_listener_recovers() {
    let pki = pki::Pki::new();
    let cancelled = AtomicBool::new(false);
    let running = || false;
    let control = Control::new(Instant::now(), &running);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control).unwrap();
    let (ready, started) = std::sync::mpsc::sync_channel(1);
    std::thread::scope(|scope| {
        let server = scope.spawn(|| {
            let check = || cancelled.load(Ordering::Acquire);
            let control = Control::new(Instant::now(), &check);
            ready.send(()).unwrap();
            listener.exchange(pki.pair(0, 1, pki::SCOPE), b"never released", &control)
        });
        started.recv_timeout(Duration::from_secs(1)).unwrap();
        let start = Instant::now();
        cancelled.store(true, Ordering::Release);
        assert_eq!(server.join().unwrap(), Err("peer_cancelled"));
        assert!(start.elapsed() < Duration::from_millis(750));
    });
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control).unwrap();
    assert!(listener.local_addr().unwrap().port() > 0);
}

fn password_endpoints(pki: &pki::Pki, live: bool) -> (PasswordServer, PasswordClient) {
    let key = pki.key(0);
    let mut material = Zeroizing::new(Vec::new());
    material.extend(Ipv4Addr::LOCALHOST.octets());
    material.extend((pki.chain(0).len() as u32).to_be_bytes());
    material.extend((key.len() as u32).to_be_bytes());
    material.extend(pki.chain(0));
    material.extend(&*key);
    let server = PasswordServer::read_local(&mut Cursor::new(&*material)).unwrap();
    let client = PasswordClient::new(
        &pki.pin(0),
        &pki.root,
        Revocations::new(&pki::hash(&pki.crls), &pki.crls).unwrap(),
        live,
    )
    .unwrap();
    (server, client)
}

#[test]
fn password_listener_uses_verified_server_tls_and_the_shared_conversation() {
    let pki = pki::Pki::new();
    let running = || false;
    let control = Control::new(Instant::now(), &running);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control).unwrap();
    let address = listener.local_addr().unwrap();
    let (server, client) = password_endpoints(&pki, false);
    std::thread::scope(|scope| {
        let owner = scope.spawn(|| {
            let running = || false;
            let control = Control::new(Instant::now(), &running);
            server.converse(&listener, &control, |wire| {
                assert_eq!(&*wire.receive()?, b"synthetic credential request");
                wire.send(b"verified response")
            })
        });
        client
            .converse(address, "peer.ekdys.test", &control, |wire| {
                wire.send(b"synthetic credential request")?;
                assert_eq!(&*wire.receive()?, b"verified response");
                Ok(())
            })
            .unwrap();
        owner.join().unwrap().unwrap();
    });
}

#[test]
fn live_plugin_calls_and_identity_checks_share_one_stream_until_logout() {
    use ekdys_peer::account::session::CommandSequence;
    const ROUNDS: usize = 300;
    use ekdys_peer::account::{live, password, plugins};
    let pki = pki::Pki::new();
    let (server, client) = password_endpoints(&pki, true);
    let lifetime = live::Lifetime::new(Instant::now());
    let control = Control::for_live(&lifetime, &|| false);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control).unwrap();
    let address = listener.local_addr().unwrap();
    let selected = password::UserSelection::new(
        &"11".repeat(32),
        &"22".repeat(32),
        &format!("user:{}", "33".repeat(16)),
    )
    .unwrap();
    std::thread::scope(|scope| {
        let owner = scope.spawn(|| {
            let lifetime = live::Lifetime::new(Instant::now());
            let network = Control::for_live(&lifetime, &|| false);
            server.converse(&listener, &network, |wire| {
                let user = password::UserSelection::parse(&wire.receive()?)?;
                wire.send(&password::challenge(&user, &wire.account_binding()?)?)?;
                assert_eq!(wire.receive()?.len(), 64);
                let identity = password::identity(&user)?;
                wire.send(&identity)?;
                let mut sequence = CommandSequence::default();
                for _ in 0..ROUNDS {
                    for (attachment, expected) in
                        [(false, "sync"), (true, "part"), (false, "notify")]
                    {
                        let frame = wire.receive_live()?;
                        let (header, body) = sequence.accept(&frame, true)?;
                        assert_eq!(header.attachment(), attachment);
                        let (_, _, input) = plugins::parse_account_call(body, attachment)?;
                        assert_eq!(input, expected);
                        wire.send_plugin_reply(header, plugins::CallReply::Rejected)?;
                    }
                    let frame = wire.receive_live()?;
                    let (header, _) = sequence.accept(&frame, true)?;
                    assert_eq!(header.opcode(), 1);
                    let mut response = header.bytes().to_vec();
                    response.extend_from_slice(&identity);
                    wire.send(&response)?;
                }
                let frame = wire.receive_live()?;
                let (logout, _) = sequence.accept(&frame, true)?;
                assert_eq!(logout.opcode(), 2);
                assert_eq!(&logout.bytes()[1..], &(4 * ROUNDS as u64 + 1).to_be_bytes());
                wire.send(logout.bytes())
            })
        });
        client
            .converse(address, "peer.ekdys.test", &control, |wire| {
                let credential = password::Credential::Password(Zeroizing::new("ab".repeat(32)));
                password::login_public(wire, &selected, credential, |session| {
                    for _ in 0..ROUNDS {
                        for result in [
                            session.call_plugin(&[1; 32], &[2; 32], "sync")?,
                            session.call_attachment(&[1; 32], &[2; 32], "part")?,
                            session.call_plugin(&[1; 32], &[2; 32], "notify")?,
                        ] {
                            assert!(matches!(result, plugins::CallReply::Rejected));
                        }
                        session.whoami()?;
                    }
                    session.logout()
                })
            })
            .unwrap();
        owner.join().unwrap().unwrap();
    });
}

#[test]
fn shared_file_transfer_streams_bounded_plain_and_compressed_bodies() {
    let pki = pki::Pki::new();
    let body = vec![0x5a; 512 * 1024 + 37];
    let hash: [u8; 32] = ring::digest::digest(&ring::digest::SHA256, &body)
        .as_ref()
        .try_into()
        .unwrap();
    let content = FileContent::new(body.len() as u64, hash).unwrap();
    let slots = FileTransfers::new(2, 1, None).unwrap();
    let running = || false;
    let release = || Ok(());
    for transfer_scope in [
        ekdys_peer::FILE_TRANSFER_SCOPE,
        ekdys_peer::COMPRESSIBLE_FILE_SCOPE,
    ] {
        let control = Control::new(Instant::now(), &running);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &control).unwrap();
        let address = listener.local_addr().unwrap();
        let send: FileTransfer<'_> = slots
            .admit([1; 32], content, control.deadline(), &running, &release)
            .unwrap();
        std::thread::scope(|scope| {
            let receiver = scope.spawn(|| {
                let receive = slots
                    .admit(
                        [2; 32],
                        content,
                        Instant::now() + Duration::from_secs(15),
                        &running,
                        &release,
                    )
                    .unwrap();
                let mut candidate = Zeroizing::new(Vec::new());
                receive
                    .receive(&listener, pki.pair(0, 1, transfer_scope), &mut *candidate)
                    .unwrap();
                assert_eq!(&*candidate, &body);
            });
            send.send(
                pki.pair(1, 0, transfer_scope),
                address,
                "peer.ekdys.test",
                &mut body.as_slice(),
            )
            .unwrap();
            receiver.join().unwrap();
        });
    }
}
