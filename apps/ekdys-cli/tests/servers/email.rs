//! Real CLI entry and encrypted local prompts against a strict admitted service.
use super::*;
use ekdys_peer::{
    Listener, Service,
    account::{Candidate, email},
};
use std::os::unix::fs::DirBuilderExt;

fn send(channel: &mut UnixStream, cipher: &LocalCipher, value: serde_json::Value) {
    let body = cipher
        .seal(0, Zeroizing::new(serde_json::to_vec(&value).unwrap()))
        .unwrap();
    channel
        .write_all(&(body.len() as u32).to_be_bytes())
        .unwrap();
    channel.write_all(&body).unwrap();
}
fn receive(channel: &mut UnixStream, cipher: &LocalCipher, tag: u8) -> serde_json::Value {
    let mut header = [0; 5];
    channel.read_exact(&mut header).unwrap();
    assert_eq!(header[0], tag);
    let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
    assert!((49..=2048).contains(&length));
    let mut body = vec![0; length];
    channel.read_exact(&mut body).unwrap();
    let plain = cipher.open(tag, &body).unwrap();
    serde_json::from_slice(&plain).unwrap()
}
#[test]
fn actual_cli_mailbox_prompts_and_receipts_stay_encrypted() {
    let pki = Pki::new();
    for (index, operation) in ["register", "recover", "change-email"].iter().enumerate() {
        let network = ekdys_peer::Control::new(Instant::now(), &|| false);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let address = listener.local_addr().unwrap();
        let directory = pki.record_path(&format!("email-client-{index}"));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let path = directory.join("servers.enc");
        let mut registry = Registry::initialize(&path, PROFILE, key(), &control()).unwrap();
        let selected = profile(
            &pki,
            "nas",
            &format!("https://peer.ekdys.test:{}", address.port()),
        );
        let saved = commit(&mut registry, Some(Change::Add(selected)));
        registry.close().unwrap();
        let (mut channel, input) = UnixStream::pair().unwrap();
        channel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        channel
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"));
        command
            .args(["server", "email"])
            .arg(&path)
            .arg(PROFILE)
            .arg(saved["sha256"].as_str().unwrap())
            .stdin(Stdio::from(OwnedFd::from(input)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = Process(Some(command.spawn().unwrap()));
        drop(command);
        channel.write_all(&[9; 32]).unwrap();
        let cipher = LocalCipher::new(Zeroizing::new([9; 32]), PROFILE).unwrap();
        let id = format!("user:{}", "3".repeat(32));
        let new_password = "5".repeat(64);
        let code = if *operation == "recover" {
            "ABCDEFGHJKLMNPQR"
        } else {
            "12345678"
        };
        let chosen_password = (*operation == "register").then_some("Chosen-fixture-42!");
        let request = serde_json::json!({"version":1,"operation":operation,"instance":"1".repeat(64),"deployment":"2".repeat(64),"email":"client@example.test","user":if *operation=="change-email" {Some(id.as_str())}else{None},"password":if *operation=="change-email" {Some("4".repeat(64))}else{None}});
        std::thread::scope(|threads| {
            let service = threads.spawn(|| {
                let mut service = Service::supervised(listener,pki.pair(1,0,email::SCOPE),Instant::now()+Duration::from_secs(30),&|| false).unwrap();
                let flow = [17;16];
                let candidate = Candidate {hash:[19;32],revision:2};
                service.respond_next(email::MAX_REQUEST,|bytes,_| {
                    let received = email::Request::parse(bytes)?;
                    assert_eq!(received.email,"client@example.test");
                    assert_eq!(serde_json::from_slice::<serde_json::Value>(&received.bytes().unwrap()).unwrap(),request,"same explicit request");
                    email::issued(&flow,email::Submission::Accepted,Instant::now()+Duration::from_secs(30))
                }).unwrap();
                service.respond_next(email::MAX_REQUEST,|bytes,_| {
                    let expected = format!("{code}{}", chosen_password.unwrap_or_default());
                    assert_eq!(email::step(bytes, &flow, 2, expected.len())?, expected.as_bytes());
                    Ok(Zeroizing::new(candidate.bytes()?))
                }).unwrap();
                service.respond_next(email::MAX_REQUEST,|bytes,_| {
                    assert_eq!(email::step(bytes,&flow,3,32)?,candidate.hash);
                    let mut receipt = serde_json::json!({"id":id,"role":"user","recordHash":ekdys_core::encoding::encode_hex(&candidate.hash),"revision":candidate.revision});
                    if chosen_password.is_none() {
                        receipt["password"] = serde_json::json!(new_password);
                    }
                    Ok(Zeroizing::new(serde_json::to_vec(&receipt).unwrap()))
                }).unwrap();
                assert_eq!(service.stats().dispatched,3);
                service.close().unwrap();
            });
            send(
                &mut channel,
                &cipher,
                serde_json::json!({"server":"nas","request":request,"chain":std::str::from_utf8(&pki.chain[0]).unwrap(),"key":std::str::from_utf8(&pki.keys[0]).unwrap()}),
            );
            let first = receive(&mut channel, &cipher, 1);
            assert_eq!(first["state"], "verification-required");
            assert!(matches!(first["remainingMs"].as_u64(), Some(1..=30_000)));
            assert!(first.get("id").is_none());
            let mut answer = serde_json::json!({"code":code});
            if let Some(password) = chosen_password {
                answer["newPassword"] = serde_json::json!(password);
            }
            send(&mut channel, &cipher, answer);
            let candidate = receive(&mut channel, &cipher, 1);
            assert_eq!(candidate["state"], "prepared");
            send(
                &mut channel,
                &cipher,
                serde_json::json!({"record_hash":candidate["recordHash"]}),
            );
            let receipt = receive(&mut channel, &cipher, 2);
            assert_eq!(receipt["id"], id);
            if chosen_password.is_some() {
                assert!(receipt.get("password").is_none());
            } else {
                assert_eq!(receipt["password"], new_password);
            }
            service.join().unwrap();
        });
        let output = child.0.take().unwrap().wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
        assert!(
            !fs::read(&path)
                .unwrap()
                .windows(new_password.len())
                .any(|v| v == new_password.as_bytes())
        );
    }
}
