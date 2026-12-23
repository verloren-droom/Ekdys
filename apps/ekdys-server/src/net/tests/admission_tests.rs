use super::*;
use crate::net::Snapshot;
use ekdys_peer::admission::DEFAULT_CONNECTION_LIMIT;

fn observe(fixture: &Fixture, condition: impl Fn(Snapshot) -> bool, budget: Duration) -> Snapshot {
    let deadline = Instant::now() + budget;
    loop {
        let snapshot = fixture.shared.metrics.snapshot();
        if condition(snapshot) {
            return snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "network observation expired: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn abandoned_upgrade_releases_the_session_without_an_actor_disconnect() {
    let fixture = Fixture::new();
    let cookie = fixture.login();
    let mut tls = fixture.tls_with(fixture.client.clone(), "localhost");
    write!(
        tls,
        "GET /ws HTTP/1.1\r\nHost: localhost:{}\r\nCookie: {cookie}\r\n\r\n",
        fixture.address.port()
    )
    .unwrap();
    tls.flush().unwrap();
    observe(
        &fixture,
        |metrics| metrics.connection_failed == 1,
        Duration::from_secs(2),
    );
    assert!(matches!(
        fixture.commands.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    assert!(
        fixture.shared.sessions.lock().unwrap().slots[0]
            .active
            .is_none()
    );
    fixture.exchange_and_close(&cookie);
}

#[test]
fn saturated_listener_rejects_all_excess_silent_connections_and_existing_client_recovers() {
    let fixture = Fixture::new();
    let cookie = fixture.login();
    let mut ws = fixture.websocket(&cookie);
    let (connection, outbound) = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            connection,
            outbound,
            ..
        } => (connection, outbound),
        _ => panic!("expected authenticated connection"),
    };
    // Keep the original production rate and window. The setup window is not
    // part of a latency measurement and never moves a planned business sample.
    thread::sleep(Duration::from_millis(1050));
    let before = fixture.shared.metrics.snapshot();
    let silent: Vec<_> = (0..DEFAULT_CONNECTION_LIMIT - 1)
        .map(|_| TcpStream::connect(fixture.address).unwrap())
        .collect();
    observe(
        &fixture,
        |s| s.tcp_accepted == before.tcp_accepted + 7,
        Duration::from_secs(1),
    );
    let excess: Vec<_> = (0..32)
        .map(|_| TcpStream::connect(fixture.address).unwrap())
        .collect();
    let saturated = observe(
        &fixture,
        |s| {
            s.tcp_accepted == before.tcp_accepted + 39
                && s.connection_limit_rejected == before.connection_limit_rejected + 32
        },
        Duration::from_secs(1),
    );
    assert_eq!(saturated.accept_rate_rejected, before.accept_rate_rejected);
    assert_eq!(saturated.spawn_failed, 0);
    assert_eq!(saturated.websocket_opened, 1);
    assert_eq!(saturated.tls_handshake.count, before.tls_handshake.count);

    // Authenticated traffic still travels through the original TLS connection
    // and actor queue while every remaining connection slot is occupied.
    ws.send(Message::Text("synthetic-under-attack".into()))
        .unwrap();
    assert!(
        matches!(fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Input { connection: id, text, .. }
        if id == connection && text.as_str() == "synthetic-under-attack")
    );
    outbound
        .try_send("synthetic-protected-response".to_owned().into())
        .unwrap();
    assert_eq!(
        ws.read().unwrap().into_text().unwrap(),
        "synthetic-protected-response"
    );

    // Do not rescue the server with attacker EOF: all seven sockets remain
    // open until the original absolute TLS deadline rejects every handshake.
    let reclaimed = observe(
        &fixture,
        |s| s.connection_failed == 7,
        Duration::from_secs(4),
    );
    assert_eq!(reclaimed.tls_failed, 7);
    assert_eq!(
        reclaimed.tls_handshake.count - before.tls_handshake.count,
        7
    );
    assert!(!fixture.shutdown.load(Ordering::Acquire));
    assert!(
        fixture
            .request("GET", "/health", "", "")
            .starts_with("HTTP/1.1 200")
    );
    ws.close(None).unwrap();
    assert!(matches!(ws.read(), Ok(Message::Close(None))));
    assert!(
        matches!(fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Disconnected { connection: id, .. } if id == connection)
    );
    drop(outbound);
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
    drop((excess, silent));
    fixture.exchange_and_close(&cookie);
    let final_snapshot = fixture.shared.metrics.snapshot();
    assert_eq!(final_snapshot.tcp_accepted, before.tcp_accepted + 41);
    assert_eq!(final_snapshot.connection_limit_rejected, 32);
    assert_eq!(final_snapshot.accept_rate_rejected, 0);
    assert_eq!(final_snapshot.connection_failed, 7);
    println!(
        "EKDYS_ADMISSION_JSON {}",
        serde_json::json!({
            "attack_connections": 39, "deadline_rejected": 7, "capacity_rejected": 32,
            "existing_authenticated_exchange": true, "new_authenticated_exchange": true,
            "network": final_snapshot,
        })
    );
    // Fixture explicitly joins Net and every registered owner on normal exit.
}

#[test]
fn network_policy_applies_at_accept_before_tls_and_recovers_on_update() {
    use ekdys_peer::admission::{Admission, Rules};
    let rules = Arc::new(Mutex::new(Arc::new(Rules::default())));
    let source = rules.clone();
    let gate = Admission::new(move || Ok(source.lock().unwrap().clone()));
    let fixture = Fixture::with_admission(from_tokens([&"1".repeat(64), &"2".repeat(64)]), gate);
    let saved = fixture.login();
    *rules.lock().unwrap() = Arc::new(Rules {
        deny: vec!["127.0.0.1".to_owned().try_into().unwrap()],
        ..Default::default()
    });
    let before = fixture.shared.metrics.snapshot();
    let mut refused = TcpStream::connect(fixture.address).unwrap();
    refused
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    assert_eq!(refused.read(&mut [0]).unwrap(), 0);
    let observed = observe(
        &fixture,
        |s| s.network_policy_rejected == 1,
        Duration::from_secs(1),
    );
    assert_eq!(observed.tls_handshake.count, before.tls_handshake.count);
    *rules.lock().unwrap() = Arc::new(Rules::default());
    fixture.exchange_and_close(&saved);
}

#[test]
fn worker_capacity_closes_excess_before_tls_and_releases_on_disconnect() {
    let fixture = Fixture::with_limits(
        from_tokens([&"1".repeat(64), &"2".repeat(64)]),
        ekdys_peer::admission::Admission::fixed(Default::default()).unwrap(),
        serde_json::from_str(r#"{"connections":{"workers":1}}"#).unwrap(),
    );
    let first = TcpStream::connect(fixture.address).unwrap();
    observe(&fixture, |s| s.tcp_accepted == 1, Duration::from_secs(1));
    let mut second = TcpStream::connect(fixture.address).unwrap();
    second
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    assert_eq!(second.read(&mut [0]).unwrap(), 0);
    let metrics = observe(
        &fixture,
        |s| s.connection_limit_rejected == 1,
        Duration::from_secs(1),
    );
    assert_eq!(metrics.tls_handshake.count, 0);
    drop(first);
    observe(
        &fixture,
        |s| s.connection_failed == 1,
        Duration::from_secs(1),
    );
    assert!(
        fixture
            .request("GET", "/health", "", "")
            .starts_with("HTTP/1.1 200")
    );
}

#[test]
fn deployment_login_rate_is_independent_of_tcp_accepts_and_active_sessions() {
    let fixture = Fixture::with_limits(
        from_tokens([&"1".repeat(64), &"2".repeat(64)]),
        ekdys_peer::admission::Admission::fixed(Default::default()).unwrap(),
        serde_json::from_str(r#"{"loginsPerSecond":1,"connections":{"acceptsPerSecond":16}}"#)
            .unwrap(),
    );
    let cookie = fixture.login();
    let output = fixture.request(
        "POST",
        "/session",
        "Content-Type: application/json\r\n",
        &format!(r#"{{"credential":"{}"}}"#, "2".repeat(64)),
    );
    // A limited login must also receive the complete rejection when the
    // client has sent only the head and is still holding its body.
    let head_only = fixture.send_request(&format!(
        "POST /session HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n",
        fixture.shared.authority
    ));
    for response in [output, head_only] {
        assert!(response.starts_with("HTTP/1.1 429 Too Many Requests\r\n"));
        assert!(!response.contains("Set-Cookie:"));
        assert_eq!(
            response.split_once("\r\n\r\n").unwrap().1,
            r#"{"error":"request_rejected"}"#
        );
    }
    fixture.exchange_and_close(&cookie);
    let snapshot = fixture.shared.metrics.snapshot();
    assert_eq!(snapshot.login_rate_rejected, 2);
    assert_eq!(snapshot.accept_rate_rejected, 0);
    assert_eq!(snapshot.connection_failed, 0);
}
