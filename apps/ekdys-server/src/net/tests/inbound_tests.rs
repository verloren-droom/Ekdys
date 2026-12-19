use super::*;
use crate::queue::Sender;
use std::sync::mpsc::TrySendError;
use tungstenite::protocol::frame::{
    Frame,
    coding::{Data, OpCode},
};

struct Connected {
    ws: tungstenite::WebSocket<StreamOwned<ClientConnection, TcpStream>>,
    subject: u8,
    connection: u64,
    outbound: Sender<zeroize::Zeroizing<String>>,
    close: Arc<AtomicBool>,
}

fn connect(fixture: &Fixture, cookie: &str, subject: u8) -> Connected {
    let ws = fixture.websocket(cookie);
    match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            subject: actual,
            connection,
            outbound,
            close,
            ..
        } => {
            assert_eq!(actual, subject);
            assert!(!close.load(Ordering::Acquire));
            Connected {
                ws,
                subject,
                connection,
                outbound,
                close,
            }
        }
        _ => panic!("expected authenticated connection"),
    }
}

fn assert_input(fixture: &Fixture, client: &Connected, expected: &str) {
    assert!(matches!(
        fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Input { subject, connection, text, .. }
            if subject == client.subject && connection == client.connection && text.as_str() == expected
    ));
}

fn respond(client: &mut Connected, response: &str) {
    client
        .outbound
        .try_send(response.to_owned().into())
        .unwrap();
    assert_eq!(client.ws.read().unwrap().into_text().unwrap(), response);
}

fn exchange(fixture: &Fixture, client: &mut Connected, value: &str) {
    client.ws.send(Message::Text(value.into())).unwrap();
    assert_input(fixture, client, value);
    respond(client, "synthetic-response");
}

#[test]
fn idle_and_fragmented_connections_leave_the_single_actor_slot_available() {
    let fixture = Fixture::with_limits(
        from_tokens([&"1".repeat(64), &"2".repeat(64)]),
        ekdys_peer::admission::Admission::fixed(Default::default()).unwrap(),
        serde_json::from_str(r#"{"actorQueue":1}"#).unwrap(),
    );
    let mut first = connect(&fixture, &fixture.login(), 1);
    let second = fixture.login_subject(2);
    first
        .ws
        .send(Message::Frame(Frame::message(
            b"held-".to_vec(),
            OpCode::Data(Data::Text),
            false,
        )))
        .unwrap();
    // A pong establishes that the first fragment reached the parser.
    first.ws.send(Message::Ping(vec![1].into())).unwrap();
    assert_eq!(first.ws.read().unwrap(), Message::Pong(vec![1].into()));
    let mut peer = connect(&fixture, &second, 2);
    exchange(&fixture, &mut peer, "active-peer");
    respond(&mut first, "before-continuation");
    first
        .ws
        .send(Message::Frame(Frame::message(
            b"input".to_vec(),
            OpCode::Data(Data::Continue),
            true,
        )))
        .unwrap();
    assert_input(&fixture, &first, "held-input");
    exchange(&fixture, &mut first, "first-again");
    exchange(&fixture, &mut peer, "peer-again");
    assert_eq!(fixture.actor_metrics.snapshot().peak_queue_depth, 1);
    assert_eq!(fixture.actor_metrics.snapshot().full, 0);
}

fn close(fixture: &Fixture, mut client: Connected) {
    client.ws.close(None).unwrap();
    assert!(matches!(client.ws.read(), Ok(Message::Close(None))));
    assert!(matches!(
        fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Disconnected { subject, connection }
            if subject == client.subject && connection == client.connection
    ));
    assert!(client.close.load(Ordering::Acquire));
}

#[test]
fn buffered_fragment_turns_deliver_outbound_then_finish_input_and_revoke_cleanly() {
    let mut fixture = Fixture::new();
    let cookie = fixture.login();
    let peer_cookie = fixture.login_subject(2);
    let mut client = connect(&fixture, &cookie, 1);
    let mut peer = connect(&fixture, &peer_cookie, 2);
    let mut fragments = vec![0x01, 0x80, 0, 0, 0, 0];
    for _ in 0..12_000 {
        fragments.extend_from_slice(&[0x00, 0x80, 0, 0, 0, 0]);
    }
    // Synthetic masked empty fragments, all below the existing 256KiB cap.
    // Send them through the real certificate-validated TLS connection.
    client.ws.get_mut().write_all(&fragments).unwrap();
    client.ws.get_mut().flush().unwrap();
    respond(&mut client, "response-before-final-fragment");
    assert_eq!(fixture.shared.metrics.snapshot().input_received, 0);
    exchange(&fixture, &mut peer, "peer-during-incomplete-input");
    client
        .ws
        .send(Message::Frame(Frame::message(
            b"completed-after-yield".to_vec(),
            OpCode::Data(Data::Continue),
            true,
        )))
        .unwrap();
    assert_input(&fixture, &client, "completed-after-yield");
    respond(&mut client, "fragment-result");
    client.close.store(true, Ordering::Release);
    assert!(
        matches!(fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Disconnected { subject: 1, connection } if connection == client.connection)
    );
    assert!(matches!(
        client.outbound.try_send("stale".to_owned().into()),
        Err(TrySendError::Disconnected(_))
    ));
    drop(client);
    let mut recovered = connect(&fixture, &cookie, 1);
    exchange(&fixture, &mut recovered, "new-owner-after-revocation");
    close(&fixture, recovered);
    close(&fixture, peer);
    fixture.shutdown.store(true, Ordering::Release);
    assert!(fixture.owner.take().unwrap().join().unwrap().is_ok());
    let metrics = fixture.shared.metrics.snapshot();
    assert_eq!(metrics.input_received, 3);
    assert_eq!(metrics.input_enqueued, 3);
    assert_eq!(metrics.inbound_byte_rate_rejected, 0);
    assert_eq!(metrics.message_rate_rejected, 0);
    assert_eq!(metrics.data_write_failed, 0);
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
    assert_eq!(fixture.actor_metrics.snapshot().depth, 0);
}

#[test]
fn empty_fragment_bytes_close_only_the_abusive_owner_and_same_cookie_recovers() {
    let mut fixture = Fixture::new();
    let cookie = fixture.login();
    let peer_cookie = fixture.login_subject(2);
    let mut peer = connect(&fixture, &peer_cookie, 2);
    let mut normal = connect(&fixture, &cookie, 1);

    normal
        .ws
        .send(Message::Frame(Frame::message(
            b"normal-".to_vec(),
            OpCode::Data(Data::Text),
            false,
        )))
        .unwrap();
    for _ in 0..3 {
        normal
            .ws
            .send(Message::Frame(Frame::message(
                Vec::<u8>::new(),
                OpCode::Data(Data::Continue),
                false,
            )))
            .unwrap();
    }
    normal
        .ws
        .send(Message::Frame(Frame::message(
            b"fragmented-input".to_vec(),
            OpCode::Data(Data::Continue),
            true,
        )))
        .unwrap();
    assert_input(&fixture, &normal, "normal-fragmented-input");
    respond(&mut normal, "normal-fragment-response");
    exchange(&fixture, &mut peer, "peer-before-empty-fragments");
    close(&fixture, normal);
    let before = fixture.shared.metrics.snapshot();
    assert_eq!(before.input_received, 2);
    assert_eq!(before.input_enqueued, 2);
    assert_eq!(before.connection_failed, 0);

    // Keep the same volume and deadline while removing artificial gaps from
    // this fixture's rate window. Runner scheduling can stretch each sleep.
    let flood = FragmentFlood::new(&fixture, &cookie, 1_048_576, Duration::ZERO);
    let (connection, outbound, closed) = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            subject: 1,
            connection,
            outbound,
            close,
            ..
        } => (connection, outbound, close),
        _ => panic!("expected the bounded fragment sender's connection"),
    };

    // Observe server termination before asking the sender to stop. The sender
    // holds its socket after its byte cap, so client EOF cannot satisfy this.
    let terminal = fixture.commands.recv_timeout(Duration::from_secs(1));
    let closed_without_external_stop = closed.load(Ordering::Acquire);
    let attempted_bytes = flood.finish();
    assert!(
        matches!(
            terminal,
            Ok(Command::Disconnected { subject: 1, connection: actual }) if actual == connection
        ),
        "server did not close the selected connection after {attempted_bytes} attempted bytes"
    );
    assert!(closed_without_external_stop);
    assert!(!fixture.shutdown.load(Ordering::Acquire));
    assert!(!peer.close.load(Ordering::Acquire));

    // Lease cleanup runs before the outer owner records its error. Observe
    // both boundaries before checking aggregates, without stopping the Net.
    let deadline = Instant::now() + Duration::from_secs(1);
    while fixture.shared.metrics.snapshot().connection_failed == 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    let rejected = fixture.shared.metrics.snapshot();
    assert_eq!(rejected.connection_failed, 1);
    assert_eq!(
        rejected.inbound_byte_rate_rejected, 1,
        "after {attempted_bytes} attempted bytes"
    );
    assert!(
        attempted_bytes > 262_144 && attempted_bytes <= 1_048_576,
        "fragment sender attempted {attempted_bytes} bytes"
    );
    assert_eq!(rejected.message_rate_rejected, 0);
    assert_eq!(rejected.input_received, before.input_received);
    assert_eq!(rejected.input_enqueued, before.input_enqueued);
    assert_eq!(rejected.input_queue_full, 0);
    assert_eq!(rejected.input_queue_disconnected, 0);
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 1);
    assert!(matches!(
        outbound.try_send("must-not-reach-retired-owner".to_owned().into()),
        Err(TrySendError::Disconnected(_))
    ));
    {
        let sessions = fixture.shared.sessions.lock().unwrap();
        assert!(sessions.slots[0].session.is_some());
        assert!(sessions.slots[0].active.is_none());
        assert!(sessions.slots[1].active.is_some());
    }

    exchange(&fixture, &mut peer, "peer-after-empty-fragment-rejection");
    let mut recovered = connect(&fixture, &cookie, 1);
    assert_ne!(recovered.connection, connection);
    exchange(&fixture, &mut recovered, "same-cookie-new-operation");
    close(&fixture, recovered);
    close(&fixture, peer);
    fixture.shutdown.store(true, Ordering::Release);
    assert!(fixture.owner.take().unwrap().join().unwrap().is_ok());

    let final_metrics = fixture.shared.metrics.snapshot();
    assert_eq!(final_metrics.connection_failed, 1);
    assert_eq!(final_metrics.inbound_byte_rate_rejected, 1);
    assert_eq!(final_metrics.message_rate_rejected, 0);
    assert_eq!(final_metrics.input_received, 4);
    assert_eq!(final_metrics.input_enqueued, 4);
    assert_eq!(final_metrics.websocket_opened, 4);
    assert_eq!(final_metrics.connect_queue_full, 0);
    assert_eq!(final_metrics.connect_queue_disconnected, 0);
    assert_eq!(final_metrics.data_write_failed, 0);
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
    assert_eq!(fixture.actor_metrics.snapshot().depth, 0);
}
