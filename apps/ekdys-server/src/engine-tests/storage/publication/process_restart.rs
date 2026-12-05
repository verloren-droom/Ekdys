//! Kill the independent Engine owner after event COMMIT returned, while its
//! application receipt remains private; reconcile with fresh process authority.
//! This is not a socket-loss, mid-COMMIT, power-loss or real-worker experiment.

use super::*;
use nix::{
    errno::Errno,
    fcntl::{FcntlArg, OFlag, fcntl},
    unistd::read,
};
use std::{
    io::{ErrorKind, Read, Write},
    os::{fd::AsFd, unix::process::ExitStatusExt},
    process::{Child, ChildStderr, ChildStdout, Command, Stdio},
};

const CHILD_MODE: &str = "EKDYS_PUBLICATION_RESTART_TEST_CHILD";
const CHILD_DIRECTORY: &str = "EKDYS_PUBLICATION_RESTART_TEST_DIRECTORY";
const TEST_NAME: &str = "engine::tests::storage::publication::process_restart::publication_process_kill_before_receipt_reconciles_the_original_key_with_new_authority";
const INPUT_BYTES: usize = 32 + ekdys_storage::SEALED_KEY_BYTES + 32;
const OUTPUT_LIMIT: usize = 4096;
const CHILD_DEADLINE: Duration = Duration::from_secs(10);
const KEY: &str = "1234567890abcdef1234567890abcdef";
const NEXT_KEY: &str = "22222222222222222222222222222222";
const COMMITTED_VALUE: &str = "EKDYS_SYNTHETIC_EVENT_COMMITTED_BEFORE_RECEIPT";
const RECOVERED_VALUE: &str = "EKDYS_SYNTHETIC_EVENT_RECOVERED_AFTER_PROCESS_EXIT";
const OTHER_PACKAGE_VALUE: &str = "EKDYS_SYNTHETIC_EVENT_DIFFERENT_PACKAGE";

/// Own only this exact test subprocess and its capture endpoints. There are no
/// descendants, reader threads, production hooks or exported native handles.
struct ChildOwner {
    process: Child,
    stdout: ChildStdout,
    stderr: ChildStderr,
    output: Zeroizing<Vec<u8>>,
    errors: Zeroizing<Vec<u8>>,
}

fn nonblocking(pipe: &impl AsFd) {
    let flags = OFlag::from_bits_retain(fcntl(pipe, FcntlArg::F_GETFL).unwrap());
    fcntl(pipe, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK)).unwrap();
}

fn drain(pipe: &mut impl Read, output: &mut Vec<u8>, remaining: &mut usize) -> bool {
    let mut bytes = Zeroizing::new([0; 1024]);
    loop {
        match pipe.read(bytes.as_mut()) {
            Ok(0) => return true,
            Ok(count) => {
                assert!(count <= *remaining, "publication child output budget");
                *remaining -= count;
                output.extend_from_slice(&bytes[..count]);
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => return false,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => panic!("publication child output unavailable"),
        }
    }
}

impl ChildOwner {
    fn new(mut process: Child) -> Self {
        let stdout = process.stdout.take().unwrap();
        let stderr = process.stderr.take().unwrap();
        let owner = Self {
            process,
            stdout,
            stderr,
            output: Zeroizing::new(Vec::new()),
            errors: Zeroizing::new(Vec::new()),
        };
        nonblocking(&owner.stdout);
        nonblocking(&owner.stderr);
        owner
    }

    fn capture(&mut self) -> bool {
        let mut remaining = OUTPUT_LIMIT - self.output.len() - self.errors.len();
        let stdout_eof = drain(&mut self.stdout, &mut self.output, &mut remaining);
        let stderr_eof = drain(&mut self.stderr, &mut self.errors, &mut remaining);
        stdout_eof && stderr_eof
    }

    fn barriers(&self, expected: &[u8]) -> usize {
        self.output
            .split_inclusive(|byte| *byte == b'\n')
            .filter(|line| line.strip_suffix(b"\n") == Some(expected))
            .count()
    }

    fn kill_after_commit(&mut self) {
        let expected = format!("publication_restart_ready {}", self.process.id());
        let deadline = Instant::now() + CHILD_DEADLINE;
        loop {
            let eof = self.capture();
            if self.barriers(expected.as_bytes()) == 1 {
                break;
            }
            assert!(!eof, "publication child exited before commit barrier");
            assert!(
                self.process.try_wait().unwrap().is_none(),
                "publication child exited before commit barrier"
            );
            assert!(
                Instant::now() < deadline,
                "publication commit barrier deadline"
            );
            thread::sleep(Duration::from_millis(5));
        }
        self.process
            .kill()
            .expect("SIGKILL the exact independent publication owner");
        let deadline = Instant::now() + CHILD_DEADLINE;
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                assert_eq!(status.signal(), Some(nix::libc::SIGKILL));
                break;
            }
            assert!(Instant::now() < deadline, "publication child reap deadline");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            self.capture(),
            "publication child output endpoints remained open"
        );
        assert_eq!(self.barriers(expected.as_bytes()), 1);
    }

    fn assert_no_disclosure(&self, fixture: &Fixture) {
        let mut root_hex = Zeroizing::new(Vec::with_capacity(64));
        for byte in fixture.root.iter() {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            root_hex.push(HEX[usize::from(byte >> 4)]);
            root_hex.push(HEX[usize::from(byte & 15)]);
        }
        let uppercase = Zeroizing::new(root_hex.to_ascii_uppercase());
        for output in [&self.output, &self.errors] {
            for protected in [
                fixture.root.as_slice(),
                root_hex.as_slice(),
                uppercase.as_slice(),
                COMMITTED_VALUE.as_bytes(),
                RECOVERED_VALUE.as_bytes(),
                OTHER_PACKAGE_VALUE.as_bytes(),
            ] {
                assert!(
                    !output
                        .windows(protected.len())
                        .any(|part| part == protected),
                    "publication child disclosed a protected value"
                );
            }
            assert!(
                !output
                    .windows(b"event_result".len())
                    .any(|part| part == b"event_result"),
                "publication receipt escaped into supervision output"
            );
        }
        assert!(self.errors.is_empty(), "publication child emitted stderr");
    }
}

impl Drop for ChildOwner {
    fn drop(&mut self) {
        if !matches!(self.process.try_wait(), Ok(Some(_))) {
            // Reap the exact child before its fixture directory can disappear.
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

fn child() -> ! {
    let directory = PathBuf::from(
        std::env::var_os(CHILD_DIRECTORY).expect("private publication child directory"),
    );
    let mut input = Zeroizing::new([0; INPUT_BYTES]);
    let stdin = std::io::stdin();
    let mut offset = 0;
    while offset < input.len() {
        // Read directly into the zeroizing owner; avoid Stdin's buffered copy.
        match read(&stdin, &mut input[offset..]) {
            Ok(0) => panic!("publication child key input incomplete"),
            Ok(count) => offset += count,
            Err(Errno::EINTR) => continue,
            Err(_) => panic!("publication child key input unavailable"),
        }
    }
    let context = Context::new(
        [0x52; 16],
        APPLICATION,
        NAMESPACE,
        Limits::new(4, 262_144).unwrap(),
    )
    .unwrap();
    let root = Zeroizing::new(<[u8; 32]>::try_from(&input[..32]).unwrap());
    let sealed_end = 32 + ekdys_storage::SEALED_KEY_BYTES;
    let expected_hash = <[u8; 32]>::try_from(&input[sealed_end..]).unwrap();
    let key = SealedKey::open(
        &input[32..sealed_end],
        &expected_hash,
        root,
        &context,
        EPOCH,
    )
    .unwrap();
    drop(input);
    let mut engine = publication_engine(
        storage_application(),
        Arc::new(selected),
        StartupAuthorization::Approved,
    );
    engine
        .create_storage(&directory.join("records.db"), key, context)
        .unwrap();
    let request = publication(&engine, "subject:1", KEY, Some(COMMITTED_VALUE));
    let receipt = result(&mut engine, "subject:1", request);
    assert_eq!(
        receipt,
        json!({"version":1,"kind":"event_result","id":1,
        "key":KEY,"status":"committed","duplicate":false})
    );
    assert_eq!(engine.metrics.accepted, 0);
    assert_eq!(engine.queue.len(), 0);
    // The original Store COMMIT has returned. Its result is only local memory:
    // no actor, socket, stdout receipt, graceful close or destructor ran yet.
    println!("\npublication_restart_ready {}", std::process::id());
    std::io::stdout().flush().unwrap();
    let mut stop = Zeroizing::new([0; 1]);
    loop {
        match read(&stdin, stop.as_mut()) {
            Err(Errno::EINTR) => continue,
            _ => panic!("publication supervisor released before the expected process kill"),
        }
    }
}

fn assert_found(engine: &mut Engine, subject: &str, key: &str, value: &str) {
    let request = publication(engine, subject, key, None);
    let found = result(engine, subject, request);
    assert_eq!(found["status"], "found");
    assert_eq!(found["topic"], "updated");
    assert!(
        found["payload"]["value"] == value,
        "persisted publication value mismatch"
    );
}

fn assert_committed(engine: &mut Engine, subject: &str, key: &str, value: &str, duplicate: bool) {
    let request = publication(engine, subject, key, Some(value));
    let id = request["id"].clone();
    assert_eq!(
        result(engine, subject, request),
        json!({"version":1,"kind":"event_result",
        "id":id,"key":key,"status":"committed","duplicate":duplicate})
    );
}

#[test]
fn publication_process_kill_before_receipt_reconciles_the_original_key_with_new_authority() {
    if std::env::var_os(CHILD_MODE).is_some() {
        child();
    }
    let fixture = Fixture::new();
    let process = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST_NAME, "--nocapture", "--test-threads=1"])
        .env(CHILD_MODE, "committed-before-receipt")
        .env(CHILD_DIRECTORY, &fixture.directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn exact independent publication test");
    assert_ne!(process.id(), std::process::id());
    let mut owner = ChildOwner::new(process);
    let mut input = owner.process.stdin.take().unwrap();
    input.write_all(fixture.root.as_ref()).unwrap();
    input.write_all(fixture.sealed.as_bytes()).unwrap();
    input.write_all(&fixture.expected_hash).unwrap();
    // Keep the anonymous pipe open: the child blocks after the commit barrier.
    owner.kill_after_commit();
    drop(input);
    owner.assert_no_disclosure(&fixture);
    fixture.assert_encrypted();

    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let mut fresh = publication_engine(
        storage_application(),
        Arc::new(move |input| {
            counted.fetch_add(1, Ordering::SeqCst);
            selected(input)
        }),
        StartupAuthorization::AwaitingConsent,
    );
    assert_eq!(fresh.request_floor("subject:1"), Ok(0));
    fresh
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let request = publication(&fresh, "subject:1", KEY, None);
    assert_eq!(
        result(&mut fresh, "subject:1", request)["code"],
        "plugin_disabled"
    );
    fresh.approve_application(Capability::AppHandle).unwrap();
    fresh.control("start app").unwrap();
    let request = publication(&fresh, "subject:1", KEY, None);
    assert_eq!(
        result(&mut fresh, "subject:1", request)["code"],
        "permission_denied"
    );
    fresh.approve_application(Capability::StorageRead).unwrap();
    let state = (
        fresh.state.clone(),
        fresh.view.clone(),
        fresh.revision(),
        fresh.input_revision(),
    );
    assert_found(&mut fresh, "subject:1", KEY, COMMITTED_VALUE);
    // Confirmation uses current read authority, no retained write grant or old
    // view token. It must not execute the selector or append a second event.
    let mut request = publication(&fresh, "subject:1", KEY, Some(COMMITTED_VALUE));
    request["revision"] = json!(9999);
    request["inputRevision"] = json!(9999);
    assert_eq!(result(&mut fresh, "subject:1", request)["duplicate"], true);
    let request = publication(&fresh, "subject:1", KEY, Some("changed original operation"));
    assert_eq!(
        result(&mut fresh, "subject:1", request)["code"],
        "publication_conflict"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let request = publication(&fresh, "subject:2", KEY, None);
    assert_eq!(
        result(&mut fresh, "subject:2", request)["status"],
        "missing"
    );
    fresh.approve_application(Capability::StorageWrite).unwrap();
    assert_committed(&mut fresh, "subject:1", NEXT_KEY, RECOVERED_VALUE, false);
    assert_committed(&mut fresh, "subject:2", KEY, COMMITTED_VALUE, false);
    assert_committed(&mut fresh, "subject:2", KEY, COMMITTED_VALUE, true);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        state,
        (
            fresh.state.clone(),
            fresh.view.clone(),
            fresh.revision(),
            fresh.input_revision()
        )
    );
    assert_eq!(fresh.metrics.accepted, 0);
    assert_eq!(fresh.queue.len(), 0);
    fresh.close_storage().unwrap();
    drop(fresh);

    // A changed exact package hash under the same application ID has a separate
    // event-key scope. This test admission helper does not widen product policy.
    let original = storage_application();
    let changed = admitted_package(
        &serde_json::to_string(original.manifest()).unwrap(),
        "changed synthetic publication source",
    );
    assert_ne!(original.sha256(), changed.sha256());
    let mut changed = publication_engine(
        changed,
        Arc::new(selected),
        StartupAuthorization::AwaitingConsent,
    );
    changed
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    changed.approve_application(Capability::AppHandle).unwrap();
    changed.control("start app").unwrap();
    changed
        .approve_application(Capability::StorageRead)
        .unwrap();
    let request = publication(&changed, "subject:1", KEY, None);
    assert_eq!(
        result(&mut changed, "subject:1", request)["status"],
        "missing"
    );
    changed
        .approve_application(Capability::StorageWrite)
        .unwrap();
    assert_committed(&mut changed, "subject:1", KEY, OTHER_PACKAGE_VALUE, false);
    assert_found(&mut changed, "subject:1", KEY, OTHER_PACKAGE_VALUE);
    changed.close_storage().unwrap();
    drop(changed);

    let mut confirmed = publication_engine(
        storage_application(),
        Arc::new(|_| panic!("reconciled publication must not execute again")),
        StartupAuthorization::Approved,
    );
    confirmed
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_found(&mut confirmed, "subject:1", KEY, COMMITTED_VALUE);
    assert_found(&mut confirmed, "subject:1", NEXT_KEY, RECOVERED_VALUE);
    assert_found(&mut confirmed, "subject:2", KEY, COMMITTED_VALUE);
    assert_committed(&mut confirmed, "subject:1", KEY, COMMITTED_VALUE, true);
    confirmed.close_storage().unwrap();
    drop(confirmed);
    fixture.assert_encrypted();
    for entry in fs::read_dir(&fixture.directory).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        for protected in [COMMITTED_VALUE, RECOVERED_VALUE, OTHER_PACKAGE_VALUE] {
            assert!(
                !bytes
                    .windows(protected.len())
                    .any(|part| part == protected.as_bytes()),
                "publication plaintext persisted outside encryption"
            );
        }
    }
    println!(
        "publication_restart_summary children=1 sigkill=1 committed_before_delivery=1 recovered=1 duplicate_confirmed=1 scope_isolated=2"
    );
}
