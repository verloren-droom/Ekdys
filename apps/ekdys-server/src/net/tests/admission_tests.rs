use super::*;
use crate::net::{MAX_CONNECTIONS, Snapshot};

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
    let silent: Vec<_> = (0..MAX_CONNECTIONS - 1)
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
        |s| s.tcp_accepted == before.tcp_accepted + 39,
        Duration::from_secs(1),
    );
    assert_eq!(
        saturated.connection_limit_rejected - before.connection_limit_rejected,
        32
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
