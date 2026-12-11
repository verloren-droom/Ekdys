//! Actual CLI process: TLS receipts stay in encrypted local result frames.
use super::*;
use ekdys_peer::{
    Control as Network, Listener,
    account::{media as protocol, password},
};
#[derive(Clone, Copy)]
enum Reply {
    Complete,
    Rejected,
    Interrupted,
    Mismatched,
}
fn request_cli(
    path: &Path,
    expected: &str,
    pki: &Pki,
    plugin: bool,
) -> (std::process::Output, Option<Zeroizing<Vec<u8>>>) {
    let (mut channel, input) = UnixStream::pair().unwrap();
    channel
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"));
    command
        .args(["server", "preview-media"])
        .arg(path)
        .arg(PROFILE)
        .arg(expected)
        .stdin(Stdio::from(OwnedFd::from(input)))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut process = Process(Some(command.spawn().unwrap()));
    drop(command);
    let cipher = LocalCipher::new(Zeroizing::new([9; 32]), PROFILE).unwrap();
    let preview = if plugin {
        serde_json::json!({"kind":"plugin","request": "{\"version\":1,\"kind\":\"data\",\"id\":1,\"revision\":1,\"inputRevision\":1,\"action\":\"preview\",\"value\":\"rgba\"}"})
    } else {
        serde_json::json!({"kind":"record","record":"image:one","revision":"1","profile":"rgba"})
    };
    let body = serde_json::json!({"preview":preview,"account":{"package":package().to_str().unwrap(),"instance":"main",
        "authority":"11".repeat(32),"deployment":"22".repeat(32),"user":format!("user:{}","33".repeat(16)),
        "password":"a".repeat(64),
        "chain":std::str::from_utf8(pki.chain(0)).unwrap(),"key":std::str::from_utf8(&pki.key(0)).unwrap()}});
    let payload = cipher
        .seal(0, Zeroizing::new(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    channel.write_all(&[9; 32]).unwrap();
    channel
        .write_all(&(payload.len() as u32).to_be_bytes())
        .unwrap();
    channel.write_all(&payload).unwrap();
    let mut header = [0; 5];
    let result = match channel.read_exact(&mut header) {
        Ok(()) => {
            assert_eq!(header[0], 2);
            let size = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
            assert!(size <= 32768);
            let mut envelope = vec![0; size];
            channel.read_exact(&mut envelope).unwrap();
            assert!(!envelope.windows(32).any(|p| p == [73; 32]));
            Some(cipher.open(2, &envelope).unwrap())
        }
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => None,
        Err(e) => panic!("private media channel: {e}"),
    };
    let output = process.0.take().unwrap().wait_with_output().unwrap();
    assert!(output.stdout.is_empty());
    assert!(
        !output
            .stderr
            .windows(64)
            .any(|s| s == "a".repeat(64).as_bytes())
    );
    (output, result)
}
fn run(reply: Reply, plugin: bool) {
    let pki = Pki::new();
    let directory = Directory::new(&pki);
    let stopped = || false;
    let network = Network::new(Instant::now(), &stopped);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();
    let mut registry = Registry::initialize(&directory.file(), PROFILE, key(), &control()).unwrap();
    commit(&mut registry, None);
    commit(
        &mut registry,
        Some(Change::Add(profile(
            &pki,
            "one",
            &format!("https://peer.ekdys.test:{}", address.port()),
        ))),
    );
    let details = commit(&mut registry, Some(Change::Default(Some("one"))));
    let expected = details["sha256"].as_str().unwrap().to_owned();
    registry.close().unwrap();
    std::thread::scope(|threads| {
        let server = threads.spawn(|| {
            let stopped = || false;
            let network = Network::new(Instant::now(), &stopped);
            let scope = if plugin {
                protocol::PLUGIN_SCOPE
            } else {
                protocol::SCOPE
            };
            listener.converse(pki.pair(1, 0, scope), &network, |c| {
                let selected = password::UserSelection::parse(&c.receive()?)?;
                c.send(&password::challenge(&selected, &c.account_binding()?)?)?;
                if c.receive()?.as_slice()
                    != b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                {
                    return Err("synthetic_password");
                }
                c.send(&password::identity(&selected)?)?;
                let raw = c.receive()?;
                let plugin_request = if plugin {
                    Some(protocol::PluginRequest::new(
                        std::str::from_utf8(&raw).unwrap().to_owned(),
                    )?)
                } else {
                    None
                };
                let request = if plugin {
                    protocol::Request::new("image:one", 1, protocol::Profile::Rgba)?
                } else {
                    protocol::Request::parse(&raw)?
                };
                if matches!(reply, Reply::Rejected) {
                    return c.send(
                        &protocol::Failure {
                            code: "media_backend_failed".into(),
                            stage: "decode".into(),
                            errno: None,
                            exit_status: Some(9),
                            diagnostic_sha256: None,
                            helper_code: None,
                            prior: None,
                        }
                        .bytes()?,
                    );
                }
                let selected = if matches!(reply, Reply::Mismatched) {
                    protocol::Request::new("other", 1, protocol::Profile::Rgba)?
                } else {
                    request
                };
                let mut header = match plugin_request {
                    Some(request) => request.header(&selected, 16384)?,
                    None => selected.header(16384)?,
                };
                if plugin && matches!(reply, Reply::Mismatched) {
                    header[1] ^= 1;
                }
                c.send(&header)?;
                for _ in 0..4 {
                    c.send(&[73; 4096])?;
                    if matches!(reply, Reply::Interrupted) {
                        return Err("synthetic_media_abort");
                    }
                }
                c.send(&[2])
            })
        });
        let (output, body) = request_cli(&directory.file(), &expected, &pki, plugin);
        match reply {
            Reply::Complete => {
                assert!(output.status.success(), "{:?}", output.stderr);
                let body = body.unwrap();
                assert_eq!(body[0], 1);
                let offset = if plugin {
                    let length = usize::from(body[1]);
                    let selection = protocol::Request::parse(&body[2..2 + length]).unwrap();
                    assert_eq!(selection.record(), "image:one");
                    assert_eq!(selection.revision(), 1);
                    2 + length
                } else {
                    1
                };
                assert_eq!(&body[offset..], &[73; 16384]);
            }
            Reply::Rejected => {
                assert!(!output.status.success());
                let body = body.unwrap();
                assert_eq!(body[0], 0);
                let v: serde_json::Value = serde_json::from_slice(&body[1..]).unwrap();
                assert_eq!(v["code"], "media_backend_failed");
                assert_eq!(v["stage"], "decode");
                assert_eq!(
                    String::from_utf8(output.stderr).unwrap().trim(),
                    "server_media_rejected"
                );
            }
            Reply::Interrupted | Reply::Mismatched => {
                assert!(!output.status.success());
                assert!(body.is_none());
            }
        }
        let server = server.join().unwrap();
        if matches!(reply, Reply::Complete | Reply::Rejected) {
            server.unwrap();
        }
    });
    Registry::open(&directory.file(), PROFILE, &expected, key(), &control())
        .unwrap()
        .close()
        .unwrap();
}
#[test]
fn encrypted_cli_preview_releases_complete_pixels_and_sanitized_failure_receipts() {
    for plugin in [false, true] {
        run(Reply::Complete, plugin);
        run(Reply::Rejected, plugin);
    }
}
#[test]
fn encrypted_cli_preview_discards_incomplete_or_mismatched_output_then_new_operation_recovers() {
    for plugin in [false, true] {
        run(Reply::Interrupted, plugin);
        run(Reply::Mismatched, plugin);
        run(Reply::Complete, plugin);
    }
}
