use super::{
    Metrics, Net, RateLimit, SessionControl, Shared,
    session::Sessions,
    tls::{Socket, WRITE_TIME, tls_config},
};
use crate::bootstrap::credentials::{
    BootstrapCredentials,
    tests::{from_subject_tokens, from_tokens},
};
use crate::{
    Command,
    queue::{QueueMetrics, Receiver, bounded},
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use std::{
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tungstenite::{Message, client::IntoClientRequest};

mod admission_tests;
#[cfg(all(feature = "sqlcipher", unix))]
mod data_tests;
mod inbound_tests;
mod login_tests;
#[cfg(any(unix, windows))]
mod shutdown_tests;
#[cfg(unix)]
mod socket_timeouts;
#[cfg(any(unix, windows))]
mod wakeup_tests;

struct Fixture {
    address: SocketAddr,
    client: Arc<ClientConfig>,
    commands: Receiver<Command>,
    actor_metrics: QueueMetrics,
    shared: Arc<Shared>,
    shutdown: Arc<AtomicBool>,
    owner: Option<JoinHandle<Result<(), &'static str>>>,
}
impl Fixture {
    fn new() -> Self {
        Self::with_credentials(from_tokens([&"1".repeat(64), &"2".repeat(64)]))
    }

    fn with_credentials(credentials: BootstrapCredentials) -> Self {
        Self::with_admission(
            credentials,
            ekdys_peer::admission::Admission::fixed(Default::default()).unwrap(),
        )
    }
    fn with_admission(
        credentials: BootstrapCredentials,
        admission: ekdys_peer::admission::Admission,
    ) -> Self {
        Self::with_limits(credentials, admission, Default::default())
    }

    fn with_limits(
        credentials: BootstrapCredentials,
        admission: ekdys_peer::admission::Admission,
        limits: super::RuntimeLimits,
    ) -> Self {
        // Generate a synthetic key only in subprocess memory/anonymous stdout.
        let generated = std::process::Command::new("openssl")
            .args([
                "req",
                "-config",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../tests/fixtures/tls/openssl.cnf"
                ),
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
                "-pkeyopt",
                "ec_param_enc:named_curve",
                "-nodes",
                "-subj",
                "/CN=localhost",
                "-addext",
                "subjectAltName=DNS:localhost",
                "-addext",
                "basicConstraints=critical,CA:FALSE",
                "-addext",
                "keyUsage=critical,digitalSignature",
                "-addext",
                "extendedKeyUsage=serverAuth",
                "-days",
                "1",
                "-keyout",
                "-",
            ])
            .output()
            .expect("OpenSSL test prerequisite");
        assert!(
            generated.status.success(),
            "OpenSSL synthetic certificate failed"
        );
        let mut material = generated.stdout;
        let tls = tls_config(&material, &material).unwrap();
        let certificate = CertificateDer::pem_slice_iter(&material)
            .next()
            .unwrap()
            .unwrap();
        material.fill(0);
        let mut roots = RootCertStore::empty();
        roots.add(certificate).unwrap();
        let client = Arc::new(
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let actor_metrics = QueueMetrics::default();
        let (bus, commands) = bounded(limits.actor_queue.get() as usize, actor_metrics.clone());
        let net = Net {
            admission,
            listener: super::listener::Listener::new(listener).unwrap(),
            address,
            shared: Arc::new(Shared {
                #[cfg(unix)]
                current: None,
                tls: Arc::new(tls),
                authority: format!("localhost:{}", address.port()),
                sessions: Arc::new(Mutex::new(Sessions {
                    credentials,
                    slots: Default::default(),
                })),
                login_rate_limit: Mutex::new(RateLimit::new(limits.logins_per_second)),
                limits,
                bus,
                metrics: Metrics::default(),
                outbound_metrics: QueueMetrics::default(),
                shutdown: shutdown.clone(),
            }),
        };
        let shared = net.shared.clone();
        let owner = thread::spawn(move || net.run());
        Self {
            address,
            client,
            commands,
            actor_metrics,
            shared,
            shutdown,
            owner: Some(owner),
        }
    }
    fn tls_with(
        &self,
        client: Arc<ClientConfig>,
        name: &'static str,
    ) -> StreamOwned<ClientConnection, TcpStream> {
        let stream = TcpStream::connect(self.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        StreamOwned::new(
            ClientConnection::new(client, ServerName::try_from(name).unwrap()).unwrap(),
            stream,
        )
    }
    fn request(&self, method: &str, path: &str, headers: &str, body: &str) -> String {
        let request = zeroize::Zeroizing::new(format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\n{headers}Content-Length: {}\r\n\r\n{body}",
            self.shared.authority,
            body.len()
        ));
        self.send_request(&request)
    }
    fn send_request(&self, request: &str) -> String {
        let mut tls = self.tls_with(self.client.clone(), "localhost");
        // Formatted writes can send the body after a header-only rejection.
        // Keep ordinary requests together. Split-body tests control their own writes.
        tls.write_all(request.as_bytes()).unwrap();
        tls.flush().unwrap();
        let mut output = String::new();
        tls.read_to_string(&mut output).unwrap();
        assert_eq!(
            tls.conn.protocol_version(),
            Some(rustls::ProtocolVersion::TLSv1_3)
        );
        output
    }
    fn login(&self) -> String {
        self.login_subject(1)
    }
    fn login_subject(&self, subject: u8) -> String {
        assert!((1..=2).contains(&subject));
        self.login_credential(&subject.to_string().repeat(64))
    }
    fn login_credential(&self, credential: &str) -> String {
        let output = self.request(
            "POST",
            "/session",
            "Content-Type: application/json\r\n",
            &format!(r#"{{"credential":"{credential}"}}"#),
        );
        assert!(output.starts_with("HTTP/1.1 200"));
        output
            .lines()
            .find_map(|line| line.strip_prefix("Set-Cookie: "))
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string()
    }
    fn websocket_request(&self, cookie: &str) -> tungstenite::handshake::client::Request {
        let mut request = format!("wss://localhost:{}/ws", self.address.port())
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("Cookie", cookie.parse().unwrap());
        request
    }
    fn websocket(
        &self,
        cookie: &str,
    ) -> tungstenite::WebSocket<StreamOwned<ClientConnection, TcpStream>> {
        tungstenite::client(
            self.websocket_request(cookie),
            self.tls_with(self.client.clone(), "localhost"),
        )
        .unwrap()
        .0
    }

    fn exchange_and_close(&self, cookie: &str) -> u64 {
        let mut ws = self.websocket(cookie);
        let (connection, outbound, close) =
            match self.commands.recv_timeout(Duration::from_secs(1)).unwrap() {
                Command::Connect {
                    connection,
                    outbound,
                    close,
                    ..
                } => (connection, outbound, close),
                _ => panic!("expected authenticated connection"),
            };
        ws.send(Message::Text("synthetic-input".into())).unwrap();
        assert!(matches!(
            self.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
            Command::Input { connection: id, text, .. }
                if id == connection && text.as_str() == "synthetic-input"
        ));
        outbound
            .try_send("synthetic-response".to_owned().into())
            .unwrap();
        assert_eq!(
            ws.read().unwrap().into_text().unwrap(),
            "synthetic-response"
        );
        ws.close(None).unwrap();
        assert!(matches!(ws.read(), Ok(Message::Close(None))));
        assert!(matches!(
            self.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
            Command::Disconnected { connection: id, .. } if id == connection
        ));
        assert!(close.load(Ordering::Acquire));
        assert_eq!(self.shared.outbound_metrics.snapshot().active_queues, 0);
        connection
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(owner) = self.owner.take() {
            let result = owner.join();
            if !thread::panicking() {
                assert!(result.unwrap().is_ok());
            }
        }
    }
}
struct FragmentFlood {
    stop: Arc<AtomicBool>,
    owner: Option<JoinHandle<usize>>,
}
impl FragmentFlood {
    fn new(fixture: &Fixture, cookie: &str, byte_limit: usize, write_interval: Duration) -> Self {
        let mut ws = fixture.websocket(cookie);
        let socket = &ws.get_mut().sock;
        socket.set_nodelay(true).unwrap();
        socket.set_write_timeout(Some(WRITE_TIME)).unwrap();
        // Empty masked non-FIN text, then empty masked continuations. The
        // message remains zero bytes regardless of the number of fragments.
        ws.get_mut().write_all(&[0x01, 0x80, 0, 0, 0, 0]).unwrap();
        ws.get_mut().flush().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let writing = stop.clone();
        let owner = thread::spawn(move || {
            let fragments = [0x00, 0x80, 0, 0, 0, 0].repeat(1024);
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut attempted = 6;
            while !writing.load(Ordering::Acquire) && Instant::now() < deadline {
                if attempted + fragments.len() > byte_limit {
                    // Keep the connection open without sending more bytes.
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                attempted += fragments.len();
                if ws
                    .get_mut()
                    .write_all(&fragments)
                    .and_then(|_| ws.get_mut().flush())
                    .is_err()
                {
                    break;
                }
                if !write_interval.is_zero() {
                    thread::sleep(write_interval);
                }
            }
            attempted
        });
        Self {
            stop,
            owner: Some(owner),
        }
    }

    fn finish(mut self) -> usize {
        self.stop.store(true, Ordering::Release);
        self.owner
            .take()
            .unwrap()
            .join()
            .expect("fragment sender owner panicked")
    }
}
impl Drop for FragmentFlood {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(owner) = self.owner.take() {
            let result = owner.join();
            if !thread::panicking() {
                result.expect("fragment sender owner panicked");
            }
        }
    }
}
#[test]
fn socket_deadline_is_absolute_and_shutdown_interrupts() {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let _peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (tcp, _) = listener.accept().unwrap();
    let shutdown = Arc::new(AtomicBool::new(false));
    let mut socket = Socket::new(
        tcp,
        Instant::now() + Duration::from_millis(30),
        Duration::from_secs(1),
        shutdown.clone(),
    )
    .unwrap();
    let started = Instant::now();
    assert!(socket.read(&mut [0]).is_err());
    assert!(started.elapsed() < Duration::from_millis(250));
    assert!(socket.control.timeout(false).is_err());
    shutdown.store(true, Ordering::Release);
    assert_eq!(
        socket.control.timeout(false).unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
}

#[test]
fn real_tls_checks_certificate_hostname_and_origin() {
    let fixture = Fixture::new();
    let health = fixture.request("GET", "/health", "", "");
    assert!(health.contains(r#"{"transport":"ready"}"#));
    assert!(health.contains("Cache-Control: no-store"));
    let wrong_origin = fixture.request(
        "POST",
        "/session",
        "Origin: https://wrong.invalid\r\nContent-Type: application/json\r\n",
        "{}",
    );
    assert!(wrong_origin.starts_with("HTTP/1.1 403"));
    let mut wrong_name = fixture.tls_with(fixture.client.clone(), "wrong.invalid");
    assert!(wrong_name.conn.complete_io(&mut wrong_name.sock).is_err());
    let empty_roots = Arc::new(
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(RootCertStore::empty())
            .with_no_client_auth(),
    );
    let mut untrusted = fixture.tls_with(empty_roots, "localhost");
    assert!(untrusted.conn.complete_io(&mut untrusted.sock).is_err());
}

#[test]
fn retired_pages_return_json_not_found_and_native_api_still_works() {
    let fixture = Fixture::new();
    for path in ["/", "/app.js", "/app.css", "/unknown"] {
        let output = fixture.request("GET", path, "", "");
        assert!(output.starts_with("HTTP/1.1 404"));
        assert!(output.contains("Content-Type: application/json\r\n"));
        assert!(!output.contains("Location:"));
        assert!(!output.contains("Set-Cookie:"));
        assert_eq!(
            output.split_once("\r\n\r\n").unwrap().1,
            r#"{"error":"request_rejected"}"#
        );
    }
    let cookie = fixture.login();
    fixture.exchange_and_close(&cookie);
}

#[test]
fn browser_requests_cannot_replace_revoke_or_claim_native_sessions() {
    for header in [
        "Origin: null\r\n".to_owned(),
        "oRiGiN:\r\n".to_owned(),
        "Sec-Fetch-Site: same-origin\r\n".to_owned(),
        "Access-Control-Request-Method: POST\r\n".to_owned(),
    ] {
        let fixture = Fixture::new();
        let cookie = fixture.login();
        let mut ws = fixture.websocket(&cookie);
        let (_outbound, close) = match fixture
            .commands
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
        {
            Command::Connect {
                outbound, close, ..
            } => (outbound, close),
            _ => panic!("expected native connection"),
        };
        let expiry = fixture.shared.sessions.lock().unwrap().slots[0]
            .session
            .as_ref()
            .unwrap()
            .expires;
        let login_used = fixture.shared.login_rate_limit.lock().unwrap().used();
        for (method, path) in [
            ("POST", "/session"),
            ("POST", "/logout"),
            ("GET", "/ws"),
            ("OPTIONS", "/session"),
        ] {
            let output =
                fixture.request(method, path, &format!("{header}Cookie: {cookie}\r\n"), "");
            assert!(output.starts_with("HTTP/1.1 403"));
            assert!(!output.contains("Set-Cookie:"));
            assert!(!output.contains("Access-Control-Allow-"));
            let sessions = fixture.shared.sessions.lock().unwrap();
            assert_eq!(
                sessions.subject_index(cookie.split_once('=').unwrap().1, Instant::now()),
                Some(0)
            );
            assert_eq!(sessions.slots[0].session.as_ref().unwrap().expires, expiry);
            assert!(!close.load(Ordering::Acquire));
            assert_eq!(
                fixture.shared.login_rate_limit.lock().unwrap().used(),
                login_used
            );
        }
        ws.send(Message::Text("native-session-preserved".into()))
            .unwrap();
        assert!(
            matches!(fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
            Command::Input { text, .. } if text.as_str() == "native-session-preserved")
        );
        let fresh = fixture.login();
        assert_ne!(cookie, fresh);
        assert!(close.load(Ordering::Acquire));
        assert!(ws.read().is_err());
        assert!(matches!(
            fixture
                .commands
                .recv_timeout(Duration::from_secs(1))
                .unwrap(),
            Command::Disconnected { .. }
        ));
        fixture.exchange_and_close(&fresh);
    }
}

#[test]
fn real_tls_hashes_cannot_replace_sessions_and_revoked_raw_tokens_stay_rejected() {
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
    let login = |credential: &str| {
        fixture.request(
            "POST",
            "/session",
            "Content-Type: application/json\r\n",
            &format!(r#"{{"credential":"{credential}"}}"#),
        )
    };
    for hash in crate::bootstrap::credentials::tests::HASHES {
        let response = login(hash);
        assert!(response.starts_with("HTTP/1.1 401"));
        assert!(!response.contains("Set-Cookie:"));
        assert!(!response.contains(hash));
        let sessions = fixture.shared.sessions.lock().unwrap();
        for (index, token) in tokens.iter().enumerate() {
            assert_eq!(sessions.subject_index(token, Instant::now()), Some(index));
            assert_eq!(
                sessions.slots[index].session.as_ref().unwrap().expires,
                expiries[index]
            );
        }
    }
    let control = SessionControl::new(Arc::clone(&fixture.shared.sessions));
    control.revoke_credential("subject:1").unwrap();
    let rejected = login(&"1".repeat(64));
    assert!(rejected.starts_with("HTTP/1.1 401"));
    assert!(!rejected.contains("Set-Cookie:"));
    {
        let sessions = fixture.shared.sessions.lock().unwrap();
        assert_eq!(sessions.subject_index(tokens[0], Instant::now()), None);
        assert_eq!(sessions.subject_index(tokens[1], Instant::now()), Some(1));
        assert_eq!(
            sessions.slots[1].session.as_ref().unwrap().expires,
            expiries[1]
        );
    }
    let recovered_cookie = fixture.login_subject(2);
    let recovered = recovered_cookie.split_once('=').unwrap().1;
    let sessions = fixture.shared.sessions.lock().unwrap();
    assert_eq!(sessions.subject_index(tokens[1], Instant::now()), None);
    assert_eq!(sessions.subject_index(recovered, Instant::now()), Some(1));
    assert_eq!(sessions.subject_index(tokens[0], Instant::now()), None);
}

#[test]
fn real_tls_reordered_bootstrap_revokes_named_identity_and_preserves_peer_login() {
    let first = "1".repeat(64);
    let second = "2".repeat(64);
    let original = [
        ("subject:operator", first.as_str()),
        ("subject:peer", second.as_str()),
    ];
    for configured in [original, [original[1], original[0]]] {
        let fixture = Fixture::with_credentials(from_subject_tokens(configured));
        let cookies = [
            fixture.login_credential(&first),
            fixture.login_credential(&second),
        ];
        let tokens = cookies
            .each_ref()
            .map(|cookie| cookie.split_once('=').unwrap().1);
        let (target, peer, peer_expiry) = {
            let sessions = fixture.shared.sessions.lock().unwrap();
            let target = sessions
                .credentials
                .index_for_id("subject:operator")
                .unwrap();
            let peer = sessions.credentials.index_for_id("subject:peer").unwrap();
            assert_eq!(
                sessions.subject_index(tokens[0], Instant::now()),
                Some(target)
            );
            assert_eq!(
                sessions.subject_index(tokens[1], Instant::now()),
                Some(peer)
            );
            (
                target,
                peer,
                sessions.slots[peer].session.as_ref().unwrap().expires,
            )
        };
        let control = SessionControl::new(Arc::clone(&fixture.shared.sessions));
        for unknown in ["1", "2", "subject:missing"] {
            assert_eq!(control.revoke(unknown), Err("invalid_subject"));
            assert_eq!(control.revoke_credential(unknown), Err("invalid_subject"));
        }
        {
            let sessions = fixture.shared.sessions.lock().unwrap();
            assert_eq!(
                sessions.subject_index(tokens[0], Instant::now()),
                Some(target)
            );
            assert_eq!(
                sessions.subject_index(tokens[1], Instant::now()),
                Some(peer)
            );
        }
        assert_eq!(control.revoke_credential("subject:operator"), Ok(()));
        assert_eq!(control.revoke_credential("subject:operator"), Ok(()));
        let old_upgrade = tungstenite::client(
            fixture.websocket_request(&cookies[0]),
            fixture.tls_with(fixture.client.clone(), "localhost"),
        );
        assert!(
            matches!(old_upgrade, Err(tungstenite::HandshakeError::Failure(
            tungstenite::Error::Http(response)
        )) if response.status() == 401)
        );
        let rejected = fixture.request(
            "POST",
            "/session",
            "Content-Type: application/json\r\n",
            &format!(r#"{{"credential":"{first}"}}"#),
        );
        assert!(rejected.starts_with("HTTP/1.1 401"));
        assert!(!rejected.contains("Set-Cookie:"));
        {
            let sessions = fixture.shared.sessions.lock().unwrap();
            assert_eq!(
                sessions.credentials.index_for_id("subject:operator"),
                Some(target)
            );
            assert_eq!(sessions.subject_index(tokens[0], Instant::now()), None);
            assert_eq!(
                sessions.subject_index(tokens[1], Instant::now()),
                Some(peer)
            );
            assert_eq!(
                sessions.slots[peer].session.as_ref().unwrap().expires,
                peer_expiry
            );
        }
        let fresh = fixture.login_credential(&second);
        let fresh_token = fresh.split_once('=').unwrap().1;
        let sessions = fixture.shared.sessions.lock().unwrap();
        assert_eq!(sessions.subject_index(tokens[1], Instant::now()), None);
        assert_eq!(
            sessions.subject_index(fresh_token, Instant::now()),
            Some(peer)
        );
        assert_eq!(sessions.subject_index(tokens[0], Instant::now()), None);
    }
}

#[test]
fn real_cookie_websocket_delivery_and_logout_cleanup() {
    let fixture = Fixture::new();
    let cookie = fixture.login();
    let mut ws = fixture.websocket(&cookie);
    let (outbound, close) = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            subject,
            outbound,
            close,
            ..
        } => {
            assert_eq!(subject, 1);
            (outbound, close)
        }
        _ => panic!("expected authenticated connection"),
    };
    // Exercise a read timeout before resuming: TLS/WS parsing must remain usable.
    thread::sleep(Duration::from_millis(60));
    ws.send(Message::Text(r#"{"request":"synthetic"}"#.into()))
        .unwrap();
    match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Input { subject, text, .. } => {
            assert_eq!(subject, 1);
            assert_eq!(text.as_str(), r#"{"request":"synthetic"}"#);
        }
        _ => panic!("expected authenticated input"),
    }
    outbound
        .try_send("synthetic-response".to_owned().into())
        .unwrap();
    assert_eq!(
        ws.read().unwrap().into_text().unwrap(),
        "synthetic-response"
    );
    let outbound_metrics = fixture.shared.outbound_metrics.snapshot();
    assert_eq!(outbound_metrics.depth, 0);
    assert_eq!(outbound_metrics.peak_depth, 1);
    assert_eq!(outbound_metrics.peak_queue_depth, 1);
    assert_eq!(outbound_metrics.enqueued, 1);
    assert_eq!(outbound_metrics.dequeued, 1);
    assert_eq!(outbound_metrics.active_queues, 1);
    let duplicate = tungstenite::client(
        fixture.websocket_request(&cookie),
        fixture.tls_with(fixture.client.clone(), "localhost"),
    );
    assert!(matches!(
        duplicate,
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)))
            if response.status() == 409
    ));
    let logout = fixture.request("POST", "/logout", &format!("Cookie: {cookie}\r\n"), "");
    assert!(logout.starts_with("HTTP/1.1 200"));
    assert!(logout.contains("Max-Age=0"));
    assert!(close.load(Ordering::Acquire));
    assert!(ws.read().is_err());
    match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Disconnected { subject, .. } => assert_eq!(subject, 1),
        _ => panic!("expected disconnect cleanup"),
    }
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
    let before_recovery = fixture.shared.metrics.snapshot();
    assert_eq!(before_recovery.http_rejected, 1);
    assert_eq!(before_recovery.websocket_opened, 1);
    assert_eq!(before_recovery.input_received, 1);
    assert_eq!(before_recovery.input_enqueued, 1);
    assert_eq!(before_recovery.data_write.count, 1);
    assert_eq!(before_recovery.data_write_failed, 0);
    assert_eq!(before_recovery.tls_handshake.count, 4);
    assert_eq!(before_recovery.tls_failed, 0);

    let fresh_cookie = fixture.login();
    let mut fresh = fixture.websocket(&fresh_cookie);
    let fresh_outbound = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect { outbound, .. } => outbound,
        _ => panic!("expected replacement connection"),
    };
    fresh.send(Message::Text("after recovery".into())).unwrap();
    match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Input { text, .. } => assert_eq!(text.as_str(), "after recovery"),
        _ => panic!("expected replacement input"),
    }
    fresh_outbound
        .try_send("recovered-response".to_owned().into())
        .unwrap();
    assert_eq!(
        fresh.read().unwrap().into_text().unwrap(),
        "recovered-response"
    );
    fresh.close(None).unwrap();
    assert!(matches!(fresh.read(), Ok(Message::Close(None))));
    assert!(matches!(
        fixture
            .commands
            .recv_timeout(Duration::from_secs(1))
            .unwrap(),
        Command::Disconnected { .. }
    ));
    let after_recovery = fixture.shared.metrics.snapshot();
    assert_eq!(after_recovery.websocket_opened, 2);
    assert_eq!(after_recovery.http_rejected, before_recovery.http_rejected);
    assert_eq!(after_recovery.input_received, 2);
    assert_eq!(after_recovery.input_enqueued, 2);
    assert_eq!(after_recovery.data_write.count, 2);
    assert_eq!(after_recovery.data_write_failed, 0);
    assert_eq!(after_recovery.tcp_accepted, 6);
    assert_eq!(after_recovery.tls_handshake.count, 6);
    assert!(after_recovery.data_write.total_us >= before_recovery.data_write.total_us);
    assert!(after_recovery.data_write.max_us >= before_recovery.data_write.max_us);
    assert!(after_recovery.data_write.total_us >= after_recovery.data_write.max_us);
}

#[test]
fn client_close_is_acknowledged_before_releasing_lease_and_same_cookie_reconnects() {
    let mut fixture = Fixture::new();
    let cookie = fixture.login();
    let first = fixture.exchange_and_close(&cookie);
    let second = fixture.exchange_and_close(&cookie);
    assert_ne!(first, second);
    fixture.shutdown.store(true, Ordering::Release);
    assert!(fixture.owner.take().unwrap().join().unwrap().is_ok());
    let metrics = fixture.shared.metrics.snapshot();
    assert_eq!(metrics.connection_failed, 0);
    assert_eq!(metrics.websocket_opened, 2);
    assert_eq!(metrics.input_received, 2);
    assert_eq!(metrics.data_write.count, 2);
    assert_eq!(metrics.data_write_failed, 0);
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
}

#[test]
fn outbound_notifications_preserve_fragmented_input_ping_and_session_reconnect() {
    use tungstenite::protocol::frame::{
        Frame,
        coding::{Data, OpCode},
    };

    let mut fixture = Fixture::new();
    let cookie = fixture.login();
    let mut ws = fixture.websocket(&cookie);
    ws.get_mut().sock.set_nodelay(true).unwrap();
    let (connection, outbound, close) = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            connection,
            outbound,
            close,
            ..
        } => (connection, outbound, close),
        _ => panic!("expected authenticated connection"),
    };
    ws.send(Message::Text("before-fragments".into())).unwrap();
    assert!(matches!(
        fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Input { connection: id, text, .. }
            if id == connection && text.as_str() == "before-fragments"
    ));
    outbound
        .try_send("before-response".to_owned().into())
        .unwrap();
    assert_eq!(ws.read().unwrap().into_text().unwrap(), "before-response");

    let continuation = |is_final| {
        Message::Frame(Frame::message(
            Vec::<u8>::new(),
            OpCode::Data(Data::Continue),
            is_final,
        ))
    };
    ws.send(Message::Frame(Frame::message(
        b"fragmented-input".to_vec(),
        OpCode::Data(Data::Text),
        false,
    )))
    .unwrap();
    let warmup = Instant::now() + Duration::from_millis(50);
    while Instant::now() < warmup {
        ws.send(continuation(false)).unwrap();
        thread::sleep(Duration::from_millis(1));
    }
    let before_marker = fixture.shared.outbound_metrics.snapshot();
    assert_eq!(before_marker.depth, 0);
    outbound
        .try_send("fragment-response".to_owned().into())
        .unwrap();
    assert_eq!(ws.read().unwrap().into_text().unwrap(), "fragment-response");
    assert!(matches!(
        fixture.commands.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    let after_marker = fixture.shared.outbound_metrics.snapshot();
    assert_eq!(after_marker.depth, 0);
    assert_eq!(after_marker.dequeued, before_marker.dequeued + 1);

    // A notification returns control to the outbound owner without completing
    // or discarding the partial input. Keep that input fragmented beyond the
    // write window, then require the Ping reply and the final input separately.
    // This does not claim the fragments occupy one uninterrupted read call.
    let fragment_started = Instant::now();
    while fragment_started.elapsed() < WRITE_TIME + Duration::from_millis(75) {
        ws.send(continuation(false)).unwrap();
        thread::sleep(Duration::from_millis(1));
    }
    let ping = b"synthetic-ping".to_vec();
    ws.send(Message::Ping(ping.clone().into())).unwrap();
    assert!(matches!(
        ws.read(),
        Ok(Message::Pong(payload)) if payload.as_ref() == ping.as_slice()
    ));
    assert!(matches!(
        fixture.commands.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    ws.send(continuation(true)).unwrap();
    assert!(matches!(
        fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Input { connection: id, text, .. }
            if id == connection && text.as_str() == "fragmented-input"
    ));

    ws.send(Message::Text("after-fragments".into())).unwrap();
    assert!(matches!(
        fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Input { connection: id, text, .. }
            if id == connection && text.as_str() == "after-fragments"
    ));
    outbound
        .try_send("after-response".to_owned().into())
        .unwrap();
    assert_eq!(ws.read().unwrap().into_text().unwrap(), "after-response");
    ws.close(None).unwrap();
    assert!(matches!(ws.read(), Ok(Message::Close(None))));
    assert!(matches!(
        fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Disconnected { connection: id, .. } if id == connection
    ));
    assert!(close.load(Ordering::Acquire));
    assert!(matches!(
        outbound.try_send("retired-response".to_owned().into()),
        Err(std::sync::mpsc::TrySendError::Disconnected(_))
    ));
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
    assert_ne!(fixture.exchange_and_close(&cookie), connection);
    fixture.shutdown.store(true, Ordering::Release);
    assert!(fixture.owner.take().unwrap().join().unwrap().is_ok());
    let metrics = fixture.shared.metrics.snapshot();
    assert_eq!(metrics.connection_failed, 0);
    assert_eq!(metrics.websocket_opened, 2);
    assert_eq!(metrics.input_received, 4);
    assert_eq!(metrics.input_enqueued, 4);
    assert_eq!(metrics.data_write.count, 4);
    assert_eq!(metrics.data_write_failed, 0);
    assert_eq!(metrics.message_rate_rejected, 0);
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
}

#[test]
fn poisoned_session_store_fails_explicitly_releases_owner_and_new_net_recovers() {
    let mut fixture = Fixture::new();
    let cookie = fixture.login();
    let _ws = fixture.websocket(&cookie);
    let (outbound, close) = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            outbound, close, ..
        } => (outbound, close),
        _ => panic!("expected authenticated connection"),
    };
    let shared = fixture.shared.clone();
    assert!(
        thread::spawn(move || {
            let _guard = shared.sessions.lock().unwrap();
            panic!("synthetic session owner failure");
        })
        .join()
        .is_err()
    );
    let logout = fixture.request("POST", "/logout", &format!("Cookie: {cookie}\r\n"), "");
    assert!(logout.starts_with("HTTP/1.1 503"));
    assert!(logout.contains(r#"{"error":"temporarily_unavailable"}"#));
    assert!(!logout.contains("session_lock_failed"));
    assert!(matches!(
        fixture
            .commands
            .recv_timeout(Duration::from_secs(1))
            .unwrap(),
        Command::Disconnected { .. }
    ));
    assert!(close.load(Ordering::Acquire));
    assert!(matches!(
        outbound.try_send("old-response".to_owned().into()),
        Err(std::sync::mpsc::TrySendError::Disconnected(_))
    ));
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
    assert!(
        fixture
            .shared
            .sessions
            .lock()
            .err()
            .expect("session store must remain poisoned")
            .into_inner()
            .slots[0]
            .active
            .is_none()
    );
    let login = fixture.request(
        "POST",
        "/session",
        "Content-Type: application/json\r\n",
        &format!(r#"{{"credential":"{}"}}"#, "1".repeat(64)),
    );
    assert!(login.starts_with("HTTP/1.1 503"));
    fixture.shutdown.store(true, Ordering::Release);
    assert!(fixture.owner.take().unwrap().join().unwrap().is_ok());
    let failed = fixture.shared.metrics.snapshot();
    assert_eq!(failed.http_rejected, 0);
    assert_eq!(failed.connection_failed, 3);

    let fresh = Fixture::new();
    let cookie = fresh.login();
    fresh.exchange_and_close(&cookie);
}

#[test]
fn panicked_connection_owner_stops_net_without_external_shutdown_and_new_net_recovers() {
    let mut fixture = Fixture::new();
    let cookie = fixture.login();
    let mut ws = fixture.websocket(&cookie);
    let (outbound, close) = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            outbound, close, ..
        } => (outbound, close),
        _ => panic!("expected authenticated connection"),
    };
    let metrics = fixture.shared.metrics.clone();
    assert!(
        thread::spawn(move || {
            metrics.update(|_| panic!("synthetic observation owner failure"));
        })
        .join()
        .is_err()
    );
    // The next actual input reaches the poisoned numeric observation, causing
    // this connection owner to panic while its authenticated lease is alive.
    ws.send(Message::Text("synthetic-input".into())).unwrap();
    let until = Instant::now() + Duration::from_secs(2);
    while !fixture.owner.as_ref().unwrap().is_finished() && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        fixture.owner.as_ref().unwrap().is_finished(),
        "network kept accepting after a connection owner panicked"
    );
    assert_eq!(
        fixture.owner.take().unwrap().join().unwrap(),
        Err("network_owner_failed")
    );
    assert!(fixture.shutdown.load(Ordering::Acquire));
    assert!(close.load(Ordering::Acquire));
    assert!(matches!(
        outbound.try_send("old-response".to_owned().into()),
        Err(std::sync::mpsc::TrySendError::Disconnected(_))
    ));
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
    assert!(
        fixture.shared.sessions.lock().unwrap().slots[0]
            .active
            .is_none()
    );
    assert!(matches!(
        fixture
            .commands
            .recv_timeout(Duration::from_secs(1))
            .unwrap(),
        Command::Disconnected { .. }
    ));

    let fresh = Fixture::new();
    let cookie = fresh.login();
    fresh.exchange_and_close(&cookie);
}

#[test]
fn http_read_failures_stay_distinct_from_protocol_rejection_and_valid_login_recovers() {
    let mut fixture = Fixture::new();
    for request in [
        "GET /health HTTP/1.1\r\nHost:".to_owned(),
        format!(
            "POST /session HTTP/1.1\r\nHost: localhost:{}\r\nContent-Type: application/json\r\nContent-Length: 10\r\n\r\n{{}}",
            fixture.address.port()
        ),
    ] {
        let mut tls = fixture.tls_with(fixture.client.clone(), "localhost");
        tls.write_all(request.as_bytes()).unwrap();
        tls.flush().unwrap();
        tls.sock.shutdown(Shutdown::Write).unwrap();
        let mut output = String::new();
        let _ = tls.read_to_string(&mut output);
        assert!(output.is_empty(), "transport failure became HTTP rejection");
    }
    let invalid = fixture.request("GET", "/health", "Host: duplicate.invalid\r\n", "");
    assert!(invalid.starts_with("HTTP/1.1 400"));
    let mut tls = fixture.tls_with(fixture.client.clone(), "localhost");
    let request = format!(
        "POST /session HTTP/1.1\r\nHost: localhost:{}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}trailing",
        fixture.address.port()
    );
    tls.write_all(request.as_bytes()).unwrap();
    let mut output = String::new();
    tls.read_to_string(&mut output).unwrap();
    assert!(output.starts_with("HTTP/1.1 400"));
    let cookie = fixture.login();
    fixture.exchange_and_close(&cookie);
    fixture.shutdown.store(true, Ordering::Release);
    assert!(fixture.owner.take().unwrap().join().unwrap().is_ok());
    let metrics = fixture.shared.metrics.snapshot();
    assert_eq!(metrics.http_rejected, 2);
    assert_eq!(metrics.connection_failed, 2);
    assert_eq!(metrics.tls_failed, 0);
    assert_eq!(metrics.websocket_opened, 1);
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);
}

#[test]
fn session_replacement_reclaims_owner_during_continuous_fragments() {
    let fixture = Fixture::new();
    let cookie = fixture.login();
    // Total bytes stay below the new independent quota even if the test owner
    // is descheduled; this journey must exercise session revocation itself.
    let flood = FragmentFlood::new(&fixture, &cookie, 65_536, Duration::from_millis(5));
    let (connection, close, outbound) = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            connection,
            close,
            outbound,
            ..
        } => (connection, close, outbound),
        _ => panic!("expected authenticated connection"),
    };
    // Allow a continuously incomplete read to begin before revoking it.
    thread::sleep(Duration::from_millis(50));
    assert!(
        !close.load(Ordering::Acquire),
        "fragment owner closed before session replacement exercised revocation"
    );
    let replacement = fixture.login();
    assert_ne!(cookie, replacement);
    assert!(close.load(Ordering::Acquire));
    let deadline = Instant::now() + Duration::from_secs(1);
    while fixture.shared.sessions.lock().unwrap().slots[0]
        .active
        .is_some()
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        fixture.shared.sessions.lock().unwrap().slots[0]
            .active
            .is_none(),
        "revoked owner retained its subject while reading empty fragments"
    );
    assert!(flood.finish() <= 65_536);
    assert!(matches!(
        fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Disconnected { subject: 1, connection: actual } if actual == connection
    ));
    assert!(matches!(
        outbound.try_send("retired-connection".to_owned().into()),
        Err(std::sync::mpsc::TrySendError::Disconnected(_))
    ));
    assert_ne!(fixture.exchange_and_close(&replacement), connection);
}

#[test]
fn tls_slow_drip_cannot_extend_absolute_deadline() {
    let mut fixture = Fixture::new();
    let mut raw = TcpStream::connect(fixture.address).unwrap();
    raw.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    raw.set_write_timeout(Some(WRITE_TIME)).unwrap();
    // An incomplete TLS record: periodic bytes cannot renew the 3s deadline.
    raw.write_all(&[0x16, 0x03, 0x01, 0x10, 0x00]).unwrap();
    let mut writer = raw.try_clone().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let drip_stop = stop.clone();
    let drip = thread::spawn(move || {
        while !drip_stop.load(Ordering::Acquire) {
            if writer.write_all(&[0]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    });
    let started = Instant::now();
    let result = raw.read(&mut [0]);
    stop.store(true, Ordering::Release);
    drip.join().unwrap();
    assert!(matches!(result, Ok(0) | Err(_)));
    assert!(started.elapsed() < Duration::from_secs(4));
    fixture.shutdown.store(true, Ordering::Release);
    let cleanup = Instant::now();
    assert!(fixture.owner.take().unwrap().join().unwrap().is_ok());
    assert!(cleanup.elapsed() < Duration::from_millis(250));
}

#[test]
fn shutdown_while_tls_record_is_partial_joins_owner() {
    let mut fixture = Fixture::new();
    let mut raw = TcpStream::connect(fixture.address).unwrap();
    raw.write_all(&[0x16, 0x03, 0x01, 0x10, 0x00, 0]).unwrap();
    thread::sleep(Duration::from_millis(30));
    fixture.shutdown.store(true, Ordering::Release);
    // Wake the current read so its next deadline check observes shutdown.
    let _ = raw.write_all(&[0]);
    let started = Instant::now();
    assert!(fixture.owner.take().unwrap().join().unwrap().is_ok());
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn message_rate_closes_only_the_old_owner_and_new_connection_recovers() {
    let mut fixture = Fixture::new();
    let cookie = fixture.login();
    // Start before the WS owner creates its fixed window. Keeping this whole
    // exchange under one second proves the boundary cannot roll during the test.
    let started = Instant::now();
    let mut ws = fixture.websocket(&cookie);
    let (_outbound, close) = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            outbound, close, ..
        } => (outbound, close),
        _ => panic!("expected authenticated connection"),
    };
    for _ in 0..32 {
        ws.send(Message::Text("synthetic-input".into())).unwrap();
        match fixture
            .commands
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
        {
            Command::Input { text, .. } => assert_eq!(text.as_str(), "synthetic-input"),
            _ => panic!("expected input before the message limit"),
        }
    }
    ws.send(Message::Text("over-message-limit".into())).unwrap();
    assert!(matches!(
        fixture
            .commands
            .recv_timeout(Duration::from_secs(1))
            .unwrap(),
        Command::Disconnected { .. }
    ));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "test did not keep all 33 messages within the owner's fixed window"
    );
    assert!(close.load(Ordering::Acquire));
    assert!(ws.read().is_err());
    let rejected = fixture.shared.metrics.snapshot();
    assert_eq!(rejected.message_rate_rejected, 1);
    assert_eq!(rejected.input_received, 33);
    assert_eq!(rejected.input_enqueued, 32);
    assert_eq!(rejected.input_queue_full, 0);
    assert_eq!(rejected.input_queue_disconnected, 0);
    assert_eq!(fixture.shared.outbound_metrics.snapshot().active_queues, 0);

    let mut fresh = fixture.websocket(&cookie);
    let (_fresh_outbound, fresh_close) = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            outbound, close, ..
        } => (outbound, close),
        _ => panic!("expected replacement connection"),
    };
    assert!(!fresh_close.load(Ordering::Acquire));
    fresh.send(Message::Text("new-operation".into())).unwrap();
    match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Input { text, .. } => assert_eq!(text.as_str(), "new-operation"),
        _ => panic!("expected a new input after reconnecting"),
    }
    // A protocol failure must remain observable even though the peer receives
    // no application rejection frame. It cannot be counted as rate protection.
    fresh.send(Message::Binary(vec![1].into())).unwrap();
    assert!(matches!(
        fixture
            .commands
            .recv_timeout(Duration::from_secs(1))
            .unwrap(),
        Command::Disconnected { .. }
    ));
    assert!(fresh.read().is_err());
    let mut final_ws = fixture.websocket(&cookie);
    let _final_outbound = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect { outbound, .. } => outbound,
        _ => panic!("expected connection after protocol failure"),
    };
    final_ws
        .send(Message::Text("after-protocol-failure".into()))
        .unwrap();
    match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Input { text, .. } => assert_eq!(text.as_str(), "after-protocol-failure"),
        _ => panic!("expected new input after protocol failure"),
    }
    final_ws.close(None).unwrap();
    assert!(matches!(
        fixture
            .commands
            .recv_timeout(Duration::from_secs(1))
            .unwrap(),
        Command::Disconnected { .. }
    ));
    // Join all connection owners before asserting their terminal counters;
    // the lease's disconnect notification precedes the outer error aggregate.
    fixture.shutdown.store(true, Ordering::Release);
    assert!(fixture.owner.take().unwrap().join().unwrap().is_ok());
    let recovered = fixture.shared.metrics.snapshot();
    assert_eq!(recovered.message_rate_rejected, 1);
    assert_eq!(recovered.connection_failed, 2);
    assert_eq!(recovered.input_received, 35);
    assert_eq!(recovered.input_enqueued, 34);
    assert_eq!(recovered.websocket_opened, 3);
    assert_eq!(recovered.input_queue_full, 0);
    assert_eq!(recovered.input_queue_disconnected, 0);
    assert_eq!(recovered.connect_queue_full, 0);
    assert_eq!(recovered.connect_queue_disconnected, 0);
}

#[test]
fn full_actor_mailbox_backpressures_input_while_outbound_and_fresh_input_recover() {
    let fixture = Fixture::new();
    let cookie = fixture.login();
    let mut ws = fixture.websocket(&cookie);
    // Keep Connect queued, then fill every remaining slot without an actor.
    let close = fixture.shared.sessions.lock().unwrap().slots[0]
        .active
        .as_ref()
        .unwrap()
        .1
        .clone();
    for id in 0..32 {
        ws.send(Message::Text(format!("synthetic-input-{id}").into()))
            .unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    while fixture.shared.metrics.snapshot().input_backpressure == 0 {
        assert!(
            Instant::now() < deadline,
            "network did not observe capacity pressure"
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert!(!close.load(Ordering::Acquire));
    assert_eq!(fixture.actor_metrics.snapshot().depth, 32);
    assert_eq!(fixture.actor_metrics.snapshot().full, 0);
    let network = fixture.shared.metrics.snapshot();
    assert_eq!((network.input_received, network.input_enqueued), (31, 31));
    assert_eq!(network.input_queue_full, 0);
    assert_eq!(network.message_rate_rejected, 0);
    let Command::Connect { outbound, .. } = fixture.commands.try_recv().unwrap() else {
        panic!("first command must be Connect");
    };
    while fixture.shared.metrics.snapshot().input_enqueued < 32 {
        assert!(
            Instant::now() < deadline,
            "freed capacity did not resume input"
        );
        thread::sleep(Duration::from_millis(1));
    }
    // Capacity is exhausted again. Flushing an earlier result must remain live.
    assert_eq!(fixture.actor_metrics.snapshot().depth, 32);
    outbound
        .try_send("synthetic-earlier-result".to_owned().into())
        .unwrap();
    assert_eq!(
        ws.read().unwrap().into_text().unwrap(),
        "synthetic-earlier-result"
    );
    assert!(!close.load(Ordering::Acquire));
    for id in 0..32 {
        assert!(matches!(fixture.commands.try_recv().unwrap(),
            Command::Input { text, .. } if text.as_str() == format!("synthetic-input-{id}")));
    }
    ws.close(None).unwrap();
    assert!(matches!(ws.read(), Ok(Message::Close(None))));
    assert!(matches!(
        fixture
            .commands
            .recv_timeout(Duration::from_secs(1))
            .unwrap(),
        Command::Disconnected { .. }
    ));
    assert!(
        fixture
            .request("GET", "/health", "", "")
            .starts_with("HTTP/1.1 200")
    );
    let mut fresh = fixture.websocket(&cookie);
    let Command::Connect {
        outbound: _fresh_outbound,
        close,
        ..
    } = fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    else {
        panic!("expected fresh connection");
    };
    assert!(!close.load(Ordering::Acquire));
    fresh
        .send(Message::Text("synthetic-fresh-input".into()))
        .unwrap();
    assert!(
        matches!(fixture.commands.recv_timeout(Duration::from_secs(1)).unwrap(),
        Command::Input { text, .. } if text.as_str() == "synthetic-fresh-input")
    );
    assert_eq!(fixture.shared.metrics.snapshot().input_queue_full, 0);
    assert_eq!(fixture.actor_metrics.snapshot().full, 0);
}

#[test]
fn unread_websocket_hits_write_deadline_and_other_requests_recover() {
    let fixture = Fixture::new();
    let cookie = fixture.login();
    let _unread = fixture.websocket(&cookie);
    let (outbound, close) = match fixture
        .commands
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
    {
        Command::Connect {
            outbound, close, ..
        } => (outbound, close),
        _ => panic!("expected authenticated connection"),
    };
    // Leave the peer unread. At most 8 queued strings exist; total offered data
    // is capped at 8 MiB and the producer stops after three seconds.
    let payload = "x".repeat(16_384);
    let started = Instant::now();
    let deadline = started + Duration::from_secs(3);
    let mut sent = 0;
    while Instant::now() < deadline && !close.load(Ordering::Acquire) {
        if sent >= 512 {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        match outbound.try_send(payload.clone().into()) {
            Ok(()) => sent += 1,
            Err(std::sync::mpsc::TrySendError::Full(_)) => thread::sleep(Duration::from_millis(2)),
            // The receiver drops just before the lease marks the owner closed.
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
    assert!(
        close.load(Ordering::Acquire),
        "unread peer did not hit bounded write failure; offered={sent}"
    );
    assert!(sent > 8, "probe did not fill past the application queue");
    let network = fixture.shared.metrics.snapshot();
    assert_eq!(network.data_write_failed, 1);
    assert!(network.data_write.count > 1);
    assert!(network.data_write.total_us >= network.data_write.max_us);
    eprintln!(
        "slow-consumer probe: queued={sent}, close_ms={}",
        started.elapsed().as_millis()
    );
    assert!(
        fixture
            .request("GET", "/health", "", "")
            .starts_with("HTTP/1.1 200")
    );
    let _fresh = fixture.websocket(&cookie);
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        assert!(Instant::now() < deadline, "new connection did not register");
        if let Command::Connect { close, .. } = fixture
            .commands
            .recv_timeout(Duration::from_millis(100))
            .unwrap()
        {
            assert!(!close.load(Ordering::Acquire));
            break;
        }
    }
}
