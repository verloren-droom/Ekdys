use super::*;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
};

fn control() -> Control {
    Control {
        argument: String::new(),
        value: None,
        excerpt: None,
        timeout_ms: 2_000,
    }
}

fn plan() -> Plan {
    serde_json::from_value(json!({
        "mode": "configure",
        "scope": "test",
        "recipient": "https://example.net:443/v1/catalog",
        "binding": "/v1/{object}:use",
        "label": "Synthetic catalog",
        "authentication": "x-service-key",
        "headers": {"service-version": "2026-01-01"},
        "response": ["/data/*/id"],
    }))
    .unwrap()
}

#[test]
fn targets_and_authorized_operations_are_checked_before_the_secret_frame() {
    let control = control();
    let mut plan = plan();
    assert!(plan.validate(&control).is_ok());
    let endpoint = Endpoint::parse(&plan.recipient).ok().unwrap();
    assert_eq!(endpoint.recipient(), "https://example.net/v1/catalog");
    assert_eq!(endpoint.port, 443);
    for value in [
        "http://example.net/catalog",
        "https://user@example.net/catalog",
        "https://example.net//catalog",
        "https://example.net/a/../catalog",
        "https://example.net/%2e/catalog",
        "https://example.net/catalog?x=y",
        "https://example.net/catalog#example",
        "https://example.net:00443/catalog",
        "https://example.net:0/catalog",
    ] {
        assert!(Endpoint::parse(value).is_err());
    }
    plan.mode = Mode::Select;
    plan.headers.clear();
    plan.response = None;
    plan.label = "object-a".into();
    plan.recipient = "https://example.net/v1/object-a:use".into();
    assert!(plan.validate(&control).is_ok());
    plan.recipient = "https://example.net/v1/object-b:use".into();
    assert_eq!(plan.validate(&control), Err(INVALID));
    plan.recipient = "https://example.net/v1/object-a:use".into();
    plan.authentication = "authorization".into();
    assert_eq!(plan.validate(&control), Err(INVALID));
    plan.authentication = "bearer".into();
    plan.headers
        .insert("host".into(), "different.example".into());
    assert_eq!(plan.validate(&control), Err(INVALID));
}

#[test]
fn read_previews_the_get_target_and_rejects_submission_fields() {
    let mut control = control();
    let mut plan = plan();
    plan.mode = Mode::Read;
    assert_eq!(plan.validate(&control), Ok(()));
    let recipient = Endpoint::parse(&plan.recipient).unwrap().recipient();
    assert_eq!(
        plan.preview(&recipient),
        json!({
            "mode": "read",
            "scope": "test",
            "recipient": "https://example.net/v1/catalog",
            "binding": "/v1/{object}:use",
            "label": "Synthetic catalog",
            "authentication": "x-service-key",
        })
    );

    control.value = Some("input".into());
    assert_eq!(plan.validate(&control), Err(INVALID));
    control.value = None;
    control.excerpt = Some(true);
    assert_eq!(plan.validate(&control), Err(INVALID));
    control.excerpt = None;
    plan.body = Some(Map::new());
    assert_eq!(plan.validate(&control), Err(INVALID));
    plan.body = None;
    plan.response = None;
    assert_eq!(plan.validate(&control), Err(INVALID));
}

#[test]
fn exactly_one_template_value_receives_the_chosen_excerpt() {
    let mut body = json!({"request":[{"data":{"$input":true}}]});
    let mut prompt = "work".to_owned();
    append_excerpt(&mut prompt, 7, b"    selected\n\tline").unwrap();
    let input = find_input(&mut body).unwrap().unwrap();
    *input = Value::String(prompt);
    assert_eq!(
        body["request"][0]["data"],
        "work\n\nSelected file excerpt (starting at line 7):\n    selected\n\tline"
    );
    for mut body in [
        json!({"first":{"$input":true},"second":{"$input":true}}),
        json!({"first":{"$input":true,"other":true}}),
        json!({"first":{"$input":false}}),
    ] {
        assert_eq!(find_input(&mut body), Err(INVALID));
    }
    assert!(append_excerpt(&mut String::new(), 0, b"text").is_err());
    assert!(append_excerpt(&mut String::new(), 1, b"\0").is_err());
}

#[test]
fn projection_keeps_selected_columns_and_indexes_and_bounds_catalog_rows() {
    let projection = Projection::parse(&[
        "/items/*/name".into(),
        "/items/*/features/*".into(),
        "/alternatives/0/value".into(),
    ])
    .unwrap();
    let value = json!({
        "items": (0..100).map(|id| json!({"name":format!("entry-{}-{id}", "a".repeat(90)),
            "features":["first", "second"], "hidden": format!("drop-{id}")})).collect::<Vec<_>>(),
        "alternatives": [{"value":"first","private":true},{"value":"second"}],
        "hidden": 3,
    });
    let serialized = value.to_string();
    let text = project(
        serialized.as_bytes(),
        &projection,
        "synthetic-key",
        Mode::Read,
    )
    .unwrap();
    assert_eq!(
        project(
            serialized.as_bytes(),
            &projection,
            "synthetic-key",
            Mode::Configure
        ),
        Ok(text.clone()),
    );
    let result: Value = serde_json::from_str(&text).unwrap();
    let rows = result["body"]["items"].as_array().unwrap();
    assert!(rows.len() < MAX_ROWS);
    assert_eq!(result["truncated"], true);
    assert_eq!(rows[0]["features"][1], "second");
    assert_eq!(result["body"]["alternatives"], json!([{"value":"first"}]));
    assert!(!text.contains("hidden"));

    assert_eq!(
        project(
            br#"{"items":[{"name":"key\u002dpart"}]}"#,
            &projection,
            "key-part",
            Mode::Configure
        ),
        Err("https_response_private"),
    );
    assert_eq!(
        project(
            br#"{"items":[{"name":"old","name":"new"}]}"#,
            &projection,
            "synthetic-key",
            Mode::Configure
        ),
        Err(INVALID_RESPONSE),
    );
    assert!(Projection::parse(&["/items/*/name".into(), "/items/0/name".into()]).is_err());
}

fn loopback_tls() -> (Arc<rustls::ClientConfig>, Arc<ServerConfig>) {
    let generated = Command::new("openssl")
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
            "/dev/stdout",
            "-out",
            "/dev/stdout",
        ])
        .output()
        .unwrap();
    assert!(generated.status.success());
    let certs = CertificateDer::pem_slice_iter(&generated.stdout)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let mut trusted = rustls::RootCertStore::empty();
    trusted.add(certs[0].clone()).unwrap();
    let client = https::configuration_with_roots(trusted, None).unwrap();
    let server = Arc::new(
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                certs,
                PrivateKeyDer::from_pem_slice(&generated.stdout).unwrap(),
            )
            .unwrap(),
    );
    (client, server)
}

#[test]
fn controlled_loopback_sends_get_and_post_and_only_delivers_projected_content() {
    let (tls, server) = loopback_tls();
    let fields = Projection::parse(&["/data/*/id".into()]).unwrap();
    for (mode, method, body) in [
        (Mode::Read, "GET", None),
        (
            Mode::Send,
            "POST",
            Some(br#"{"body":"chosen text"}"#.as_slice()),
        ),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let authority = format!("localhost:{port}");
        let peer = server.clone();
        let deadline = Instant::now() + Duration::from_secs(3);
        let serving = thread::spawn(move || {
            let socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline);
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("unexpected accept error: {error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let stream = StreamOwned::new(ServerConnection::new(peer).unwrap(), socket);
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line, format!("{method} /data HTTP/1.1\r\n"));
            let mut found = false;
            let mut bytes = 0;
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if line == "authorization: Bearer synthetic-key\r\n" {
                    found = true;
                }
                if let Some(size) = line.strip_prefix("Content-Length: ") {
                    bytes = size.trim().parse::<usize>().unwrap();
                }
            }
            assert!(found);
            let mut request = vec![0; bytes];
            reader.read_exact(&mut request).unwrap();
            assert_eq!(request, body.unwrap_or_default());
            let response = br#"{"data":[{"id":"visible","metadata":"not selected"}]}"#;
            let stream = reader.get_mut();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response.len()
            )
            .unwrap();
            stream.write_all(response).unwrap();
            stream.conn.send_close_notify();
            stream.flush().unwrap();
        });
        let result = request_json(
            https::Request {
                host: "localhost",
                authority: &authority,
                address: Ipv4Addr::LOCALHOST,
                port,
                path: "/data",
                max: 4096,
                expected: None,
            },
            &[("authorization", "Bearer synthetic-key")],
            body,
            &tls,
            &Budget(deadline),
        );
        serving.join().unwrap();
        let text = project(&result.unwrap(), &fields, "synthetic-key", mode).unwrap();
        assert_eq!(
            text,
            r#"{"body":{"data":[{"id":"visible"}]},"truncated":false}"#
        );
    }
}
