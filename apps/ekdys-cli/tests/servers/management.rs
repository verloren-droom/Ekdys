//! The real CLI delivers both confirmation and results on its encrypted channel.
use super::*;
use ekdys_peer::{
    Control as Network, Listener,
    account::{management, password},
};
fn run(wrong_role: bool, lost_result: bool) {
    let pki = Pki::new();
    let directory = Directory::new(&pki);
    let network = Network::new(Instant::now(), &|| false);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();
    let mut registry = Registry::initialize(&directory.file(), PROFILE, key(), &control()).unwrap();
    commit(&mut registry, None);
    let details = commit(
        &mut registry,
        Some(Change::Add(profile(
            &pki,
            "one",
            &format!("https://peer.ekdys.test:{}", address.port()),
        ))),
    );
    let expected = details["sha256"].as_str().unwrap().to_owned();
    registry.close().unwrap();
    std::thread::scope(|threads| {
        let task = threads.spawn(|| {
            let network = Network::new(Instant::now(), &|| false);
            listener.converse(pki.pair(1, 0, management::SCOPE), &network, |c| {
                let selected = password::UserSelection::parse(&c.receive()?)?;
                c.send(&password::challenge(&selected, &c.account_binding()?)?)?;
                assert_eq!(
                    c.receive()?.as_slice(),
                    b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                );
                c.send(&if wrong_role {
                    password::identity(&selected)?
                } else {
                    management::identity(&selected)?
                })?;
                let request = management::Request::parse(&c.receive()?)?;
                assert_eq!(request.action, management::Action::Restart);
                let hash = request.confirmation(&selected)?;
                c.send(&hash)?;
                let confirmation = c.receive()?;
                assert_eq!(confirmation.len(), 96);
                assert_eq!(confirmation[..32], hash);
                if lost_result {
                    return Err("synthetic_lost_result");
                }
                let mut response = hash.to_vec();
                response.extend(b"{\"state\":\"ready\",\"generation\":2}");
                c.send(&response)
            })
        });
        let (mut channel, input) = UnixStream::pair().unwrap();
        channel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"));
        command
            .args(["server", "manage"])
            .arg(directory.file())
            .arg(PROFILE)
            .arg(&expected)
            .stdin(Stdio::from(OwnedFd::from(input)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = Process(Some(command.spawn().unwrap()));
        drop(command);
        let cipher = LocalCipher::new(Zeroizing::new([9; 32]), PROFILE).unwrap();
        let request = serde_json::json!({"server":"one","authority":"11".repeat(32),"deployment":"22".repeat(32),"user":format!("user:{}","33".repeat(16)),"action":"restart","password":"a".repeat(64),"chain":std::str::from_utf8(pki.chain(0)).unwrap(),"key":std::str::from_utf8(&pki.key(0)).unwrap()});
        channel.write_all(&[9; 32]).unwrap();
        send_private(&mut channel, &cipher, &request);
        let confirmation = read_private(&mut channel, &cipher);
        if wrong_role {
            assert!(confirmation.is_none());
        } else {
            let (tag, value) = confirmation.unwrap();
            assert_eq!(tag, 1);
            assert_eq!(value["action"], "restart");
            send_private(
                &mut channel,
                &cipher,
                &serde_json::json!({"confirmation":value["confirmation"]}),
            );
            let result = read_private(&mut channel, &cipher);
            if lost_result {
                assert!(result.is_none());
            } else {
                let (tag, value) = result.unwrap();
                assert_eq!(tag, 2);
                assert_eq!(value["generation"], 2);
            }
        }
        let output = child.0.take().unwrap().wait_with_output().unwrap();
        assert!(output.stdout.is_empty());
        assert_eq!(output.status.success(), !wrong_role && !lost_result);
        if lost_result {
            assert_eq!(output.stderr, b"peer_management_unknown\n");
        }
        assert!(
            !output
                .stderr
                .windows(64)
                .any(|s| s == "a".repeat(64).as_bytes())
        );
        assert_eq!(task.join().unwrap().is_ok(), !wrong_role && !lost_result);
    });
}
#[test]
fn management_cli_confirms_exact_action_and_keeps_results_private() {
    run(false, false);
}
#[test]
fn management_cli_refuses_user_role_and_does_not_replay_unknown() {
    run(true, false);
    run(false, true);
}
