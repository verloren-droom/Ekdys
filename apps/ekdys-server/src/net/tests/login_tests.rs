use super::*;
use crate::net::{connection::route, http::read_head, tls::HANDSHAKE_TIME};
use rustls::ServerConnection;
use std::sync::mpsc;

enum LoginInput {
    Split,
    Escaped,
    Json(String),
    SplitTrailing,
    BufferedTrailing,
    Truncated,
}

struct LoginResponse {
    output: String,
    result: Result<(), &'static str>,
    head_bytes: usize,
    body_bytes: usize,
    buffered_bytes: usize,
}

/// Exercise the one production route after a real TLS head-consumed barrier.
/// This private listener shares the fixture's sessions and certificate, but
/// deliberately does not claim Net::run admission or handshake metrics.
fn login_request(fixture: &Fixture, input: LoginInput) -> LoginResponse {
    let body = match &input {
        LoginInput::Json(body) => body.clone(),
        LoginInput::Escaped => format!(r#"{{"\u0063redential":"{}"}}"#, "\\u0031".repeat(64)),
        _ => format!(r#"{{"credential":"{}"}}"#, "1".repeat(64)),
    };
    let mut header = format!(
        "POST /session HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        fixture.shared.authority,
        body.len()
    );
    if matches!(input, LoginInput::BufferedTrailing) {
        // read_head's first 2048-byte read contains the whole declared body;
        // the same TLS record retains the forbidden extra byte inside rustls.
        let padding = 2048 - header.len() - "X-Padding: \r\n\r\n".len() - body.len();
        header.push_str(&format!("X-Padding: {}\r\n", "p".repeat(padding)));
    }
    header.push_str("\r\n");
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let tcp = TcpStream::connect_timeout(&listener.local_addr().unwrap(), Duration::from_secs(2))
        .unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
    let (server, _) = listener.accept().unwrap();
    drop(listener);
    let shared = fixture.shared.clone();
    let (consumed, ready) = mpsc::sync_channel(1);
    thread::scope(|scope| {
        let owner = scope.spawn(move || {
            let deadline = Instant::now() + HANDSHAKE_TIME;
            let socket = Socket {
                tcp: server,
                #[cfg(any(not(unix), target_os = "aix"))]
                applied_read_timeout: None,
                #[cfg(any(not(unix), target_vendor = "apple", target_os = "aix"))]
                applied_write_timeout: None,
                timeout_updates: (0, 0),
                #[cfg(test)]
                write_blocked: None,
                deadline,
                write_deadline: deadline,
                poll: HANDSHAKE_TIME,
                shutdown: shared.shutdown.clone(),
                close: None,
                #[cfg(unix)]
                wakeup: None,
            };
            let mut tls =
                StreamOwned::new(ServerConnection::new(shared.tls.clone()).unwrap(), socket);
            let head = read_head(&mut tls).unwrap();
            let observation = (
                head.raw.len(),
                head.raw.len() - head.end,
                tls.conn
                    .process_new_packets()
                    .unwrap()
                    .plaintext_bytes_to_read(),
            );
            consumed.send(()).unwrap();
            (route(tls, head, shared), observation)
        });
        let mut tls = StreamOwned::new(
            ClientConnection::new(
                fixture.client.clone(),
                ServerName::try_from("localhost").unwrap(),
            )
            .unwrap(),
            tcp,
        );
        let mut wire = header.into_bytes();
        if matches!(input, LoginInput::BufferedTrailing) {
            wire.extend_from_slice(body.as_bytes());
            wire.push(b'x');
        }
        assert_eq!(tls.write(&wire).unwrap(), wire.len());
        tls.flush().unwrap();
        ready.recv_timeout(HANDSHAKE_TIME).unwrap();
        if !matches!(input, LoginInput::BufferedTrailing) {
            let mut wire = body.into_bytes();
            if matches!(input, LoginInput::SplitTrailing) {
                wire.push(b'x');
            } else if matches!(input, LoginInput::Truncated) {
                wire.pop();
            }
            // One complete small write puts the valid JSON and suffix in the
            // same TLS record only after read_head consumed the earlier record.
            assert_eq!(tls.write(&wire).unwrap(), wire.len());
            tls.flush().unwrap();
            if matches!(input, LoginInput::Truncated) {
                tls.sock.shutdown(Shutdown::Write).unwrap();
            }
        }
        let mut output = String::new();
        let _ = tls.read_to_string(&mut output);
        drop(tls);
        let (result, (head_bytes, body_bytes, buffered_bytes)) = owner.join().unwrap();
        LoginResponse {
            output,
            result,
            head_bytes,
            body_bytes,
            buffered_bytes,
        }
    })
}

#[test]
fn split_login_trailing_data_preserves_both_sessions_before_valid_relogin_recovers() {
    trailing_login_journey(LoginInput::SplitTrailing);
}

fn trailing_login_journey(input: LoginInput) {
    let fixture = Fixture::new();
    let cookies = [fixture.login_subject(1), fixture.login_subject(2)];
    let [(first, first_registration), (second, second_registration)] =
        cookies.each_ref().map(|cookie| {
            let client = fixture.websocket(cookie);
            let registration = match fixture
                .commands
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
            {
                Command::Connect {
                    subject,
                    connection,
                    close,
                    outbound,
                    ..
                } => (subject, connection, close, outbound),
                _ => panic!("expected authenticated connection"),
            };
            (client, registration)
        });
    let mut clients = [first, second];
    let registrations = [first_registration, second_registration];
    let tokens = cookies
        .each_ref()
        .map(|cookie| cookie.split_once('=').unwrap().1);
    let expiries = {
        let sessions = fixture.shared.sessions.lock().unwrap();
        sessions
            .slots
            .each_ref()
            .map(|slot| slot.session.as_ref().unwrap().expires)
    };
    for (index, client) in clients.iter_mut().enumerate() {
        client.send(Message::Text("before-framing".into())).unwrap();
        assert!(matches!(
            fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
            Command::Input { subject, connection, text, .. }
                if subject == registrations[index].0
                    && connection == registrations[index].1 && text.as_str() == "before-framing"
        ));
        registrations[index]
            .3
            .try_send("before-response".to_owned().into())
            .unwrap();
        assert_eq!(
            client.read().unwrap().into_text().unwrap(),
            "before-response"
        );
    }
    let buffered = matches!(input, LoginInput::BufferedTrailing);
    let malformed = login_request(&fixture, input);
    let closes = registrations
        .each_ref()
        .map(|(_, _, close, _)| close.load(Ordering::Acquire));
    let retained = {
        let sessions = fixture.shared.sessions.lock().unwrap();
        std::array::from_fn::<_, 2, _>(|index| {
            (
                sessions.subject_index(tokens[index], Instant::now()),
                sessions.slots[index]
                    .session
                    .as_ref()
                    .map(|session| session.expires),
            )
        })
    };
    // Observe the candidate's effects before explicitly finishing every socket.
    // The expected red assertion comes only after both old owners are released.
    for mut client in clients {
        let _ = client.close(None);
        let _ = client.read();
    }
    let disconnected = [(); 2].map(|()| fixture.commands.recv_timeout(Duration::from_secs(1)));

    assert!(malformed.result.is_ok());
    if buffered {
        assert_eq!(malformed.head_bytes, 2048);
        assert_eq!(malformed.body_bytes, r#"{"credential":""}"#.len() + 64);
        assert_eq!(malformed.buffered_bytes, 1);
    } else {
        assert_eq!(
            malformed.body_bytes, 0,
            "body arrived before the head barrier"
        );
        assert_eq!(malformed.buffered_bytes, 0);
        assert!(malformed.head_bytes > 0);
    }
    let is_bad_request = malformed.output.starts_with("HTTP/1.1 400");
    let has_cookie = malformed.output.contains("Set-Cookie:");
    let retained_subjects = retained.map(|(subject, _)| subject);
    assert!(
        is_bad_request,
        "login rejection: status400={is_bad_request}, cookie={has_cookie}, closed={closes:?}, old_subjects={retained_subjects:?}"
    );
    assert!(!has_cookie);
    assert_eq!(closes, [false, false]);
    for index in 0..2 {
        assert_eq!(retained[index], (Some(index), Some(expiries[index])));
        assert!(disconnected.iter().any(|command| matches!(
            command,
            Ok(Command::Disconnected { subject, connection })
                if *subject == registrations[index].0 && *connection == registrations[index].1
        )));
    }
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
    fixture.exchange_and_close(&cookies[0]);
    fixture.exchange_and_close(&cookies[1]);

    // A complete body must succeed without waiting for request EOF. Reuse the
    // real private route so these extra probes do not consume Net's burst quota.
    let recovered = login_request(&fixture, LoginInput::Escaped);
    assert!(recovered.result.is_ok());
    assert!(recovered.output.starts_with("HTTP/1.1 200"));
    let replacement = recovered
        .output
        .lines()
        .find_map(|line| line.strip_prefix("Set-Cookie: "))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    assert!(replacement != cookies[0]);
    let rejected = tungstenite::client(
        fixture.websocket_request(&cookies[0]),
        fixture.tls_with(fixture.client.clone(), "localhost"),
    );
    assert!(matches!(rejected,
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)))
            if response.status() == 401
    ));
    fixture.exchange_and_close(&replacement);
    let sessions = fixture.shared.sessions.lock().unwrap();
    assert_eq!(sessions.subject_index(tokens[0], Instant::now()), None);
    assert_eq!(sessions.subject_index(tokens[1], Instant::now()), Some(1));
    assert_eq!(
        sessions.slots[1].session.as_ref().unwrap().expires,
        expiries[1]
    );
}

#[test]
fn invalid_login_objects_preserve_live_peers_then_escaped_credentials_recover() {
    let token = "1".repeat(64);
    for body in [
        format!(r#"["{token}"]"#),
        format!(r#"{{"credential":"{token}","\u0063redential":"{token}"}}"#),
        format!(r#"{{"credential":"{token}","extra":{{"nested":[1]}}}}"#),
        format!(r#"{{"credential":"{token}"}} {{}}"#),
    ] {
        trailing_login_journey(LoginInput::Json(body));
    }
}

#[test]
fn login_body_in_head_with_buffered_tls_suffix_preserves_sessions_then_recovers() {
    trailing_login_journey(LoginInput::BufferedTrailing);
}

#[test]
fn truncated_split_login_remains_a_transport_failure_and_complete_body_needs_no_eof() {
    let fixture = Fixture::new();
    let cookies = [fixture.login_subject(1), fixture.login_subject(2)];
    let tokens = cookies
        .each_ref()
        .map(|cookie| cookie.split_once('=').unwrap().1);
    let expiries = {
        let sessions = fixture.shared.sessions.lock().unwrap();
        sessions
            .slots
            .each_ref()
            .map(|slot| slot.session.as_ref().unwrap().expires)
    };
    let truncated = login_request(&fixture, LoginInput::Truncated);
    assert_eq!(truncated.result, Err("http_body_failed"));
    assert!(truncated.output.is_empty());
    assert_eq!(truncated.body_bytes, 0);
    {
        let sessions = fixture.shared.sessions.lock().unwrap();
        for index in 0..2 {
            assert_eq!(
                sessions.subject_index(tokens[index], Instant::now()),
                Some(index)
            );
            assert_eq!(
                sessions.slots[index].session.as_ref().unwrap().expires,
                expiries[index]
            );
        }
    }
    let complete = login_request(&fixture, LoginInput::Split);
    assert!(complete.result.is_ok());
    assert!(complete.output.starts_with("HTTP/1.1 200"));
    let replacement = complete
        .output
        .lines()
        .find_map(|line| line.strip_prefix("Set-Cookie: "))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    fixture.exchange_and_close(&replacement);
    fixture.exchange_and_close(&cookies[1]);
}
