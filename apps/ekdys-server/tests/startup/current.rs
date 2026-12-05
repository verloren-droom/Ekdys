//! Real process management of synthetic independent state; no live deployment.
use super::*;

#[test]
fn supervised_current_cli_preserves_state_while_waiting_beyond_a_single_request_deadline() {
    exercise_current_service("supervise", 1, true);
}
#[test]
fn deployment_current_cli_handles_more_than_64_checks_and_closes_at_its_budget() {
    exercise_current_service("deployment", 65, false);
}
fn exercise_current_service(mode: &str, requests: usize, idle: bool) {
    use ekdys_peer::{
        Control,
        current::{Client, Operation, SCOPE, Selection},
    };
    use ekdys_server::current::Authority;
    use zeroize::Zeroizing;
    let directory = accounts::Directory::new();
    let pki = pki::Pki::new();
    let selected = Selection {
        deployment: [11; 32],
        instance: [12; 32],
        revision: 0,
        hash: [13; 32],
    };
    let owner = Authority::initialize(
        &directory.path(),
        selected,
        Zeroizing::new([71; 32]),
        &|| Ok(()),
    )
    .unwrap();
    let expected = owner.record_hash().unwrap();
    owner.close().unwrap();
    let roots = directory.path().with_file_name("roots.pem");
    let chain = directory.path().with_file_name("chain.pem");
    let crls = directory.path().with_file_name("crls.pem");
    fs::write(&roots, &pki.root).unwrap();
    fs::write(&chain, pki.chain(1)).unwrap();
    fs::write(&crls, &pki.crls).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .args(["current", mode])
        .arg(directory.path())
        .arg(hex(&selected.deployment))
        .arg(expected)
        .arg("127.0.0.1:0")
        .arg(roots)
        .arg(chain)
        .arg(crls)
        .arg(pki::hash(&pki.crls))
        .arg(pki.pin(0))
        .args([&requests.to_string(), "25"])
        .stdin(Stdio::piped());
    let mut child = ChildOwner::spawn_with_stdout_limit(
        command,
        OutputMode::Capture,
        OutputMode::Capture,
        1024 + requests * 512,
    )
    .unwrap();
    let mut input = child.take_stdin().unwrap();
    input.write_all(&[71; 32]).unwrap();
    input.write_all(&pki.key(1)).unwrap();
    drop(input);
    let line = child
        .first_stdout_line(Instant::now() + Duration::from_secs(5))
        .unwrap()
        .expect("listener ready");
    let listening = std::str::from_utf8(&line).unwrap();
    let address = listening
        .trim()
        .strip_prefix("current_listening ")
        .expect("listener ready")
        .parse()
        .unwrap();
    let client = Client::new(
        &pki.pair(0, 1, SCOPE),
        address,
        "peer.ekdys.test",
        &pki.pin(1),
    )
    .unwrap();
    // Human mailbox interaction must not consume a not-yet-accepted request's budget.
    if idle {
        std::thread::sleep(Duration::from_secs(16));
    }
    let mut offset = line.len();
    for _ in 0..requests {
        client
            .execute(
                selected,
                Operation::Check,
                None,
                &Control::new(Instant::now(), &|| false),
            )
            .unwrap();
        // The deployment controller consumes every public receipt; retaining an
        // unread stdout socket is backpressure, not a network failure.
        let receipt = child
            .stdout_line_after(&mut offset, Instant::now() + Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let receipt: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
        assert_eq!(receipt["currentHash"], hex(&selected.hash));
    }
    let (result, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
    assert!(!timed_out && result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty());
    assert_eq!(
        std::str::from_utf8(&result.stdout).unwrap().lines().count(),
        requests + 2
    );
}

#[test]
fn current_cli_encrypts_refuses_stale_selection_and_explicitly_reactivates() {
    let directory = accounts::Directory::new();
    let deployment = "11".repeat(32);
    let instance = "22".repeat(32);
    let directory_hash = "33".repeat(32);
    let root = [71; 32];
    let invoke = |mode: &str, tail: &[&str], key: &[u8]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command
            .args(["current", mode])
            .arg(directory.path())
            .arg(&deployment)
            .args(tail)
            .stdin(Stdio::piped());
        let mut child =
            ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
        child.take_stdin().unwrap().write_all(key).unwrap();
        let (output, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
        assert!(!timed_out);
        for bytes in [&output.stdout, &output.stderr] {
            assert!(!bytes.windows(root.len()).any(|part| part == root));
            assert!(!bytes.windows(64).any(|part| part == hex(&root).as_bytes()));
        }
        output
    };
    let report = |output: Output| {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let initial = report(invoke("init", &[&instance, "0", &directory_hash], &root));
    let original = fs::read(directory.path()).unwrap();
    assert_eq!(original.len(), ekdys_server::current::CIPHERTEXT_BYTES);
    assert_eq!(
        fs::metadata(directory.path()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        !original
            .windows(64)
            .any(|part| part == directory_hash.as_bytes())
    );
    let first_hash = initial["stateHash"].as_str().unwrap();
    assert_eq!(report(invoke("inspect", &[first_hash], &root)), initial);
    assert!(!invoke("inspect", &[first_hash], &[72; 32]).status.success());
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    let revoked = report(invoke("revoke", &[first_hash, "1"], &root));
    assert_eq!(revoked["active"], false);
    assert_eq!(revoked["generation"], 2);
    assert!(!invoke("inspect", &[first_hash], &root).status.success());
    let revoked_hash = revoked["stateHash"].as_str().unwrap();
    assert!(
        !invoke(
            "activate",
            &[revoked_hash, "2", &instance, "0", &directory_hash],
            &root
        )
        .status
        .success()
    );
    let fresh = "44".repeat(32);
    let active = report(invoke(
        "activate",
        &[revoked_hash, "2", &fresh, "0", &directory_hash],
        &root,
    ));
    assert_eq!(active["active"], true);
    assert_eq!(active["instance"], fresh);
    assert_eq!(active["generation"], 3);
}
