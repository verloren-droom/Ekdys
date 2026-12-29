//! Kill a real product Store owner at transaction boundaries, then recover
//! through a new Host. Process termination is not a power-loss simulation.

use super::*;
use crate::EventKey;
use nix::{
    errno::Errno,
    fcntl::{FcntlArg, OFlag, fcntl},
    unistd::read,
};
use std::{
    io::{ErrorKind, Read, Write},
    os::fd::AsFd,
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{Child, ChildStderr, ChildStdout, Command, Stdio},
    time::Instant,
};

const CHILD_MODE: &str = "EKDYS_STORAGE_CRASH_TEST_MODE";
const CHILD_DIRECTORY: &str = "EKDYS_STORAGE_CRASH_TEST_DIRECTORY";
const TEST_NAME: &str = "store::tests::crash::process_kill_recovers_writes_and_copies_without_inherited_authority_or_duplicate_commit";
const EVENT_TEST_NAME: &str =
    "store::tests::crash::event_process_kill_recovers_create_only_keys_and_logical_usage";
const INPUT_BYTES: usize = 32 + crate::SEALED_KEY_BYTES + 16 + crate::SEALED_KEY_BYTES;
const OTHER_RECORD: &str = "draft:other";
const OTHER_VALUE: &[u8] = b"EKDYS_SYNTHETIC_SECOND_COMMITTED_DRAFT";
const EXISTING_EVENT: &[u8] = b"EKDYS_SYNTHETIC_EXISTING_COMMITTED_EVENT";
const OUTPUT_LIMIT: usize = 4096;
const CHILD_DEADLINE: Duration = Duration::from_secs(10);

struct ChildOwner {
    process: Child,
    stdout: ChildStdout,
    stderr: ChildStderr,
    output: Zeroizing<Vec<u8>>,
    errors: Zeroizing<Vec<u8>>,
}

fn set_nonblocking(pipe: &impl AsFd) {
    let flags = OFlag::from_bits_retain(fcntl(pipe, FcntlArg::F_GETFL).unwrap());
    fcntl(pipe, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK)).unwrap();
}

fn drain(pipe: &mut impl Read, output: &mut Vec<u8>, remaining: &mut usize) -> bool {
    let mut bytes = Zeroizing::new([0; 1024]);
    loop {
        match pipe.read(bytes.as_mut()) {
            Ok(0) => return true,
            Ok(count) => {
                assert!(count <= *remaining, "storage-crash child output budget");
                *remaining -= count;
                output.extend_from_slice(&bytes[..count]);
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => return false,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => panic!("read storage-crash child output: {error}"),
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
        set_nonblocking(&owner.stdout);
        set_nonblocking(&owner.stderr);
        owner
    }

    fn read_output(&mut self) -> bool {
        let mut remaining = OUTPUT_LIMIT - self.output.len() - self.errors.len();
        let stdout_eof = drain(&mut self.stdout, &mut self.output, &mut remaining);
        let stderr_eof = drain(&mut self.stderr, &mut self.errors, &mut remaining);
        stdout_eof && stderr_eof
    }

    fn assert_no_disclosure(&self, fixture: &Fixture) {
        let mut encoded = Zeroizing::new(Vec::with_capacity(64));
        for byte in fixture.wrapping_root.iter() {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            encoded.push(HEX[usize::from(byte >> 4)]);
            encoded.push(HEX[usize::from(byte & 15)]);
        }
        let uppercase = Zeroizing::new(encoded.to_ascii_uppercase());
        for output in [&self.output, &self.errors] {
            for secret in [
                fixture.wrapping_root.as_slice(),
                encoded.as_slice(),
                uppercase.as_slice(),
                ORIGINAL,
                CANDIDATE,
                RECOVERED,
                OTHER_VALUE,
                EXISTING_EVENT,
            ] {
                assert!(
                    !output.windows(secret.len()).any(|window| window == secret),
                    "storage-crash child disclosed protected input or record content"
                );
            }
        }
        assert!(self.errors.is_empty(), "storage-crash child emitted stderr");
    }

    fn barriers(&self, expected: &[u8]) -> usize {
        self.output
            .split_inclusive(|byte| *byte == b'\n')
            .filter(|line| line.strip_suffix(b"\n") == Some(expected))
            .count()
    }

    fn kill_at_barrier(&mut self, mode: &str) {
        let expected = format!("storage_crash_child_ready {mode}");
        let started = Instant::now();
        loop {
            let eof = self.read_output();
            if self.barriers(expected.as_bytes()) == 1 {
                break;
            }
            assert!(!eof, "storage-crash child exited before its exact barrier");
            assert!(
                self.process.try_wait().unwrap().is_none(),
                "storage-crash child exited before its exact barrier"
            );
            assert!(
                started.elapsed() < CHILD_DEADLINE,
                "storage-crash child barrier deadline"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        // The barrier is supervision only. The child has not acknowledged its
        // operation to an application and still owns every pending resource.
        self.process
            .kill()
            .expect("kill the exact ready Store owner");
        let started = Instant::now();
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                assert_eq!(status.signal(), Some(nix::libc::SIGKILL));
                break;
            }
            assert!(
                started.elapsed() < CHILD_DEADLINE,
                "storage-crash child reap deadline"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            self.read_output(),
            "storage-crash output pipes remained open"
        );
        assert_eq!(self.barriers(expected.as_bytes()), 1);
    }
}

impl Drop for ChildOwner {
    fn drop(&mut self) {
        if !matches!(self.process.try_wait(), Ok(Some(_))) {
            // This exact private child starts no descendants. Reap on every
            // assertion failure before its owned fixture directory is removed.
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

fn open_key(fixture: &Fixture, sealed: &SealedKey, epoch: u64) -> DataKey {
    SealedKey::open(
        sealed.as_bytes(),
        &sealed.hash(),
        Zeroizing::new(*fixture.wrapping_root),
        &fixture.context,
        epoch,
    )
    .unwrap()
}

fn expect_records(store: &mut Store, host: &Host, revision: u64, value: &[u8]) {
    expect_record(store, host, revision, value);
    let other = store
        .begin_read(host, OTHER_RECORD)
        .unwrap()
        .finish(host)
        .unwrap()
        .unwrap();
    assert_eq!(other.revision, 2);
    assert!(
        other.value.as_slice() == OTHER_VALUE,
        "second_record_mismatch"
    );
}

fn expect_snapshot(
    store: &mut Store,
    host: &Host,
    record_revision: u64,
    value: &[u8],
    global_revision: u64,
) {
    // Record CAS revisions advance independently. The Store's global revision
    // starts at initialization and advances for every committed record change.
    expect_records(store, host, record_revision, value);
    assert_eq!(store.usage.revision, global_revision as i64);
    assert_eq!(store.usage.records, 2);
    assert_eq!(store.usage.bytes, (value.len() + OTHER_VALUE.len()) as i64);
}

fn unapproved_host() -> Host {
    let mut host = Host::new().unwrap();
    host.install(Manifest {
        format_version: 1,
        description: None,
        repository: None,
        name: PLUGIN.into(),
        version: "0.1.1".into(),
        author: None,
        api_version: 1,
        target: "server".into(),
        main: ekdys_core::PluginEntry::JavaScript,
        dependencies: Vec::new(),
        contributions: Vec::new(),
        resources: Vec::new(),
        resource_packs: None,
        permissions: [Capability::StorageRead, Capability::StorageWrite]
            .into_iter()
            .map(|capability| Permission {
                capability,
                scope: "self".into(),
                purpose: "Recover synthetic encrypted drafts after abrupt owner termination".into(),
                required: true,
            })
            .collect(),
    })
    .unwrap();
    host
}

fn recover_owner(fixture: &Fixture, path: &Path, key: DataKey) -> (Host, Store) {
    let mut host = unapproved_host();
    let mut store = Store::open(path, key, fixture.context.clone(), &host).unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("plugin_disabled")
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(1),
                CANDIDATE,
                crate::Compression::Disabled
            )
            .err(),
        Some("plugin_disabled")
    );
    assert_eq!(host.enable(PLUGIN).unwrap_err().code(), "permission_denied");
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        host.decide(PLUGIN, capability, Consent::Allow, Duration::from_secs(60))
            .unwrap();
    }
    host.enable(PLUGIN).unwrap();
    (host, store)
}

fn ready_and_park<T>(mode: &str, _held: &T) -> ! {
    // libtest writes its test label without a trailing newline. Only a whole
    // exact receipt can authorize the parent to kill this private child.
    println!("\nstorage_crash_child_ready {mode}");
    std::io::stdout().flush().unwrap();
    loop {
        std::thread::park();
    }
}

fn spawn_owner(fixture: &Fixture, mode: &str, test: &str, target_key: &SealedKey) -> ChildOwner {
    let process = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(CHILD_MODE, mode)
        .env(CHILD_DIRECTORY, &fixture.directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the exact private storage-crash test");
    let mut owner = ChildOwner::new(process);
    let mut pipe = owner.process.stdin.take().unwrap();
    pipe.write_all(fixture.wrapping_root.as_ref()).unwrap();
    pipe.write_all(fixture.sealed_key.as_bytes()).unwrap();
    pipe.write_all(fixture.context.store_id()).unwrap();
    pipe.write_all(target_key.as_bytes()).unwrap();
    drop(pipe);
    owner
}

fn event_key(value: u8) -> EventKey {
    EventKey::new([0x91; 32], "subject:synthetic", [value; 16]).unwrap()
}

fn event_value() -> Zeroizing<Vec<u8>> {
    Zeroizing::new(
        CANDIDATE
            .iter()
            .copied()
            .cycle()
            .take(MAX_RECORD_BYTES)
            .collect(),
    )
}

fn expect_event(store: &mut Store, host: &Host, key: u8, expected: Option<&[u8]>) {
    let record = store
        .begin_event_read(host, &event_key(key))
        .unwrap()
        .finish(host)
        .unwrap();
    match (record, expected) {
        (Some(record), Some(value)) => {
            assert_eq!(record.revision, 1);
            assert!(
                record.value.as_slice() == value,
                "event_crash_record_mismatch"
            );
        }
        (None, None) => {}
        _ => panic!("event_crash_record_presence_mismatch"),
    }
}

fn expect_event_snapshot(
    store: &mut Store,
    host: &Host,
    draft_revision: u64,
    draft: &[u8],
    committed: bool,
) {
    expect_records(store, host, draft_revision, draft);
    expect_event(store, host, 1, Some(EXISTING_EVENT));
    let value = event_value();
    expect_event(store, host, 2, committed.then_some(value.as_slice()));
    let records = 3 + i64::from(committed);
    let bytes = (draft.len()
        + OTHER_VALUE.len()
        + EXISTING_EVENT.len()
        + if committed { MAX_RECORD_BYTES } else { 0 }) as i64;
    assert_eq!(store.usage.records, records);
    assert_eq!(store.usage.bytes, bytes);
    assert_eq!(
        store.usage.revision,
        draft_revision as i64 + 3 + i64::from(committed)
    );
    assert!(validate_context(store.connection().unwrap(), &store.context).unwrap() == store.usage);
    validate_records(store.connection().unwrap(), store.usage).unwrap();
    let actual: i64 = store
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM ekdys_records", [], |row| row.get(0))
        .unwrap();
    assert_eq!(actual, records);
    let events: i64 = store
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM ekdys_records WHERE substr(record_id,1,1)='!'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(events, 1 + i64::from(committed));
}

fn child(mode: &str) -> ! {
    let directory = PathBuf::from(
        std::env::var_os(CHILD_DIRECTORY).expect("private storage-crash child directory"),
    );
    let mut input = Zeroizing::new([0; INPUT_BYTES]);
    let stdin = std::io::stdin();
    let mut size = 0;
    // Read directly into zeroizing memory. Stdin's ordinary Read adapter may
    // retain a copy of the wrapping root in its separate internal buffer.
    while size < input.len() {
        match read(&stdin, &mut input[size..]) {
            Ok(0) => panic!("storage-crash child key input is incomplete"),
            Ok(count) => size += count,
            Err(Errno::EINTR) => continue,
            Err(_) => panic!("storage-crash child key input is unavailable"),
        }
    }
    let mut trailing = Zeroizing::new([0; 1]);
    loop {
        match read(&stdin, trailing.as_mut()) {
            Ok(0) => break,
            Ok(_) => panic!("storage-crash child key input has trailing bytes"),
            Err(Errno::EINTR) => continue,
            Err(_) => panic!("storage-crash child key input is unavailable"),
        }
    }
    let root = Zeroizing::new(<[u8; 32]>::try_from(&input[..32]).unwrap());
    let source_end = 32 + crate::SEALED_KEY_BYTES;
    let store_end = source_end + 16;
    let context = Context::new(
        input[source_end..store_end].try_into().unwrap(),
        PLUGIN,
        "subject:synthetic",
        Limits::new(4, 4 * MAX_RECORD_BYTES as u64).unwrap(),
    )
    .unwrap();
    let key = |range: std::ops::Range<usize>, epoch| {
        let sealed = &input[range];
        let hash = ring::digest::digest(&ring::digest::SHA256, sealed);
        SealedKey::open(
            sealed,
            hash.as_ref().try_into().unwrap(),
            Zeroizing::new(*root),
            &context,
            epoch,
        )
        .unwrap()
    };
    let host = authorized_host();
    let mut source = Store::open(
        &directory.join("records.db"),
        key(32..source_end, KEY_EPOCH),
        context.clone(),
        &host,
    )
    .unwrap();
    expect_records(&mut source, &host, 1, ORIGINAL);
    match mode {
        "write-prepared" => {
            let pending = source
                .begin_write(
                    &host,
                    RECORD,
                    Some(1),
                    CANDIDATE,
                    crate::Compression::Disabled,
                )
                .unwrap();
            ready_and_park(mode, &pending)
        }
        "write-committed" => {
            assert_eq!(write(&mut source, &host, Some(1), CANDIDATE), 2);
            ready_and_park(mode, &source)
        }
        "copy-prepared" => {
            let pending = source
                .begin_copy(
                    &host,
                    &directory.join("copy/records.db"),
                    key(store_end..INPUT_BYTES, KEY_EPOCH + 1),
                    &|| false,
                )
                .unwrap();
            ready_and_park(mode, &pending)
        }
        "copy-committed" => {
            let destination = source
                .begin_copy(
                    &host,
                    &directory.join("copy/records.db"),
                    key(store_end..INPUT_BYTES, KEY_EPOCH + 1),
                    &|| false,
                )
                .unwrap()
                .commit(&host)
                .unwrap();
            ready_and_park(mode, &(&source, &destination))
        }
        "event-prepared" | "event-committed" => {
            expect_event_snapshot(&mut source, &host, 1, ORIGINAL, false);
            let value = event_value();
            let pending = source
                .begin_event_write(&host, &event_key(2), &value)
                .unwrap();
            assert_eq!(pending.revision, 1);
            if mode == "event-prepared" {
                // begin_event_write has executed the real INSERT and shared
                // quota update in the original IMMEDIATE transaction.
                let transaction = pending.transaction.as_ref().unwrap();
                assert!(!transaction.is_autocommit());
                let rows: i64 = transaction
                    .query_row("SELECT count(*) FROM ekdys_records", [], |row| row.get(0))
                    .unwrap();
                assert_eq!(rows, 4);
                let usage = validate_context(transaction, &context).unwrap();
                assert!(usage == pending.next_usage);
                assert_eq!(usage.records, 4);
                assert_eq!(
                    usage.bytes,
                    (ORIGINAL.len() + OTHER_VALUE.len() + EXISTING_EVENT.len() + MAX_RECORD_BYTES)
                        as i64
                );
                ready_and_park(mode, &pending)
            }
            assert_eq!(pending.commit(&host), Ok(1));
            expect_event_snapshot(&mut source, &host, 1, ORIGINAL, true);
            // This supervision receipt is never an event publication ACK.
            ready_and_park(mode, &source)
        }
        _ => panic!("invalid storage-crash child mode"),
    }
}

#[test]
fn process_kill_recovers_writes_and_copies_without_inherited_authority_or_duplicate_commit() {
    if let Ok(mode) = std::env::var(CHILD_MODE) {
        child(&mode);
    }
    for mode in [
        "write-prepared",
        "write-committed",
        "copy-prepared",
        "copy-committed",
    ] {
        let fixture = Fixture::new();
        let host = authorized_host();
        let mut source = fixture.create(&host);
        assert_eq!(write(&mut source, &host, None, ORIGINAL), 1);
        assert_eq!(
            source
                .begin_write(
                    &host,
                    OTHER_RECORD,
                    None,
                    OTHER_VALUE,
                    crate::Compression::Disabled
                )
                .unwrap()
                .commit(&host)
                .unwrap(),
            2
        );
        expect_snapshot(&mut source, &host, 1, ORIGINAL, 3);
        source.close().unwrap();
        drop(source);
        let target_key = SealedKey::generate(
            Zeroizing::new(*fixture.wrapping_root),
            &fixture.context,
            KEY_EPOCH + 1,
        )
        .unwrap();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(fixture.directory.join("copy"))
            .unwrap();
        let mut owner = spawn_owner(&fixture, mode, TEST_NAME, &target_key);
        owner.kill_at_barrier(mode);
        owner.assert_no_disclosure(&fixture);

        // No owner is reopened before the old process has actually died and
        // been reaped. Its directory lease and grant state cannot be reused.
        let (fresh_host, mut recovered) = recover_owner(
            &fixture,
            &fixture.directory.join("records.db"),
            fixture.key(),
        );
        let committed = mode == "write-committed";
        let (record_revision, value, global_revision) = if committed {
            (2, CANDIDATE, 4)
        } else {
            (1, ORIGINAL, 3)
        };
        expect_snapshot(
            &mut recovered,
            &fresh_host,
            record_revision,
            value,
            global_revision,
        );
        if committed {
            // A lost application ACK does not authorize replaying the same
            // compare-and-set against its original revision.
            assert_eq!(
                recovered
                    .begin_write(
                        &fresh_host,
                        RECORD,
                        Some(1),
                        CANDIDATE,
                        crate::Compression::Disabled
                    )
                    .err(),
                Some("storage_revision_conflict")
            );
            expect_snapshot(
                &mut recovered,
                &fresh_host,
                record_revision,
                value,
                global_revision,
            );
        }

        let mut copy = match mode {
            "copy-prepared" => {
                let target = fixture.directory.join("copy/records.db");
                assert_eq!(
                    Store::open(
                        &target,
                        open_key(&fixture, &target_key, KEY_EPOCH + 1),
                        fixture.context.clone(),
                        &fresh_host,
                    )
                    .err(),
                    Some("storage_schema_failed")
                );
                assert_eq!(
                    Store::create(
                        &target,
                        open_key(&fixture, &target_key, KEY_EPOCH + 1),
                        fixture.context.clone(),
                        &fresh_host,
                    )
                    .err(),
                    Some("storage_exists")
                );
                // Keep the failed candidate. Recovery is an explicit request
                // to a distinct directory with an independently sealed key.
                let retry = fixture.directory.join("retry/records.db");
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(retry.parent().unwrap())
                    .unwrap();
                let retry_key = SealedKey::generate(
                    Zeroizing::new(*fixture.wrapping_root),
                    &fixture.context,
                    KEY_EPOCH + 2,
                )
                .unwrap();
                let mut destination = recovered
                    .begin_copy(
                        &fresh_host,
                        &retry,
                        open_key(&fixture, &retry_key, KEY_EPOCH + 2),
                        &|| false,
                    )
                    .unwrap()
                    .commit(&fresh_host)
                    .unwrap();
                destination.close().unwrap();
                drop(destination);
                Some(recover_owner(
                    &fixture,
                    &retry,
                    open_key(&fixture, &retry_key, KEY_EPOCH + 2),
                ))
            }
            "copy-committed" => Some(recover_owner(
                &fixture,
                &fixture.directory.join("copy/records.db"),
                open_key(&fixture, &target_key, KEY_EPOCH + 1),
            )),
            _ => None,
        };
        if let Some((copy_host, destination)) = copy.as_mut() {
            expect_snapshot(destination, copy_host, 1, ORIGINAL, 3);
            assert_eq!(
                destination.begin_read(&fresh_host, RECORD).err(),
                Some("storage_wrong_host")
            );
            assert_eq!(
                recovered.begin_read(copy_host, RECORD).err(),
                Some("storage_wrong_host")
            );
        }
        assert_eq!(
            write(
                &mut recovered,
                &fresh_host,
                Some(record_revision),
                RECOVERED
            ),
            record_revision + 1
        );
        if let Some((copy_host, mut destination)) = copy {
            // The source remains usable while the complete destination keeps
            // its own snapshot; neither copy phase retires the original key.
            expect_snapshot(&mut destination, &copy_host, 1, ORIGINAL, 3);
            destination.close().unwrap();
        }
        recovered.close().unwrap();
        drop(recovered);
        let (confirmation_host, mut confirmed) = recover_owner(
            &fixture,
            &fixture.directory.join("records.db"),
            fixture.key(),
        );
        assert_eq!(
            confirmed.begin_read(&fresh_host, RECORD).err(),
            Some("storage_wrong_host")
        );
        expect_snapshot(
            &mut confirmed,
            &confirmation_host,
            record_revision + 1,
            RECOVERED,
            global_revision + 1,
        );
        confirmed.close().unwrap();
    }
    println!(
        "\nstorage_crash_summary phases=4 sigkill=4 write_uncommitted=1 write_committed=1 copy_uncommitted=1 copy_committed=1 recovered=4"
    );
}

#[test]
fn event_process_kill_recovers_create_only_keys_and_logical_usage() {
    if let Ok(mode) = std::env::var(CHILD_MODE) {
        child(&mode);
    }
    for mode in ["event-prepared", "event-committed"] {
        let fixture = Fixture::new();
        let host = authorized_host();
        let mut source = fixture.create(&host);
        assert_eq!(write(&mut source, &host, None, ORIGINAL), 1);
        assert_eq!(
            source
                .begin_write(
                    &host,
                    OTHER_RECORD,
                    None,
                    OTHER_VALUE,
                    crate::Compression::Disabled
                )
                .unwrap()
                .commit(&host),
            Ok(2)
        );
        assert_eq!(
            source
                .begin_event_write(&host, &event_key(1), EXISTING_EVENT)
                .unwrap()
                .commit(&host),
            Ok(1)
        );
        expect_event_snapshot(&mut source, &host, 1, ORIGINAL, false);
        source.close().unwrap();
        drop(source);

        // Reuse the exact supervised child and fixed secret pipe. The event
        // modes never open a copy target or consume that frame's target key.
        let mut owner = spawn_owner(&fixture, mode, EVENT_TEST_NAME, &fixture.sealed_key);
        owner.kill_at_barrier(mode);
        owner.assert_no_disclosure(&fixture);
        let mut fresh_host = unapproved_host();
        let mut recovered = Store::open(
            &fixture.directory.join("records.db"),
            fixture.key(),
            fixture.context.clone(),
            &fresh_host,
        )
        .unwrap();
        for key in [1, 2] {
            assert_eq!(
                recovered
                    .begin_event_read(&fresh_host, &event_key(key))
                    .err(),
                Some("plugin_disabled")
            );
            assert_eq!(
                recovered
                    .begin_event_write(&fresh_host, &event_key(key), RECOVERED)
                    .err(),
                Some("plugin_disabled")
            );
        }
        assert_eq!(
            fresh_host.enable(PLUGIN).unwrap_err().code(),
            "permission_denied"
        );
        for capability in [Capability::StorageRead, Capability::StorageWrite] {
            fresh_host
                .decide(PLUGIN, capability, Consent::Allow, Duration::from_secs(60))
                .unwrap();
        }
        fresh_host.enable(PLUGIN).unwrap();
        assert_eq!(
            recovered.begin_event_read(&host, &event_key(1)).err(),
            Some("storage_wrong_host")
        );
        let committed = mode == "event-committed";
        expect_event_snapshot(&mut recovered, &fresh_host, 1, ORIGINAL, committed);
        let original_usage = recovered.usage;
        let value = event_value();
        if committed {
            for body in [value.as_slice(), RECOVERED] {
                assert_eq!(
                    recovered
                        .begin_event_write(&fresh_host, &event_key(2), body)
                        .err(),
                    Some("storage_revision_conflict")
                );
                assert!(recovered.usage == original_usage);
                expect_event_snapshot(&mut recovered, &fresh_host, 1, ORIGINAL, true);
            }
        } else {
            // The same logical publication can be explicitly retried after
            // reconciliation proved that its original transaction was absent.
            assert_eq!(
                recovered
                    .begin_event_write(&fresh_host, &event_key(2), &value)
                    .unwrap()
                    .commit(&fresh_host),
                Ok(1)
            );
        }
        expect_event_snapshot(&mut recovered, &fresh_host, 1, ORIGINAL, true);
        let full_usage = recovered.usage;
        assert_eq!(
            recovered
                .begin_event_write(&fresh_host, &event_key(2), &value)
                .err(),
            Some("storage_revision_conflict")
        );
        assert_eq!(
            recovered
                .begin_event_write(&fresh_host, &event_key(3), RECOVERED)
                .err(),
            Some("storage_quota_exceeded")
        );
        assert!(recovered.usage == full_usage);
        assert_eq!(write(&mut recovered, &fresh_host, Some(1), RECOVERED), 2);
        expect_event_snapshot(&mut recovered, &fresh_host, 2, RECOVERED, true);
        recovered.close().unwrap();
        drop(recovered);

        let (confirmation_host, mut confirmed) = recover_owner(
            &fixture,
            &fixture.directory.join("records.db"),
            fixture.key(),
        );
        assert_eq!(
            confirmed.begin_event_read(&fresh_host, &event_key(2)).err(),
            Some("storage_wrong_host")
        );
        expect_event_snapshot(&mut confirmed, &confirmation_host, 2, RECOVERED, true);
        assert_eq!(
            confirmed
                .begin_event_write(&confirmation_host, &event_key(2), &value)
                .err(),
            Some("storage_revision_conflict")
        );
        confirmed.close().unwrap();
    }
    println!(
        "\nstorage_event_crash_summary phases=2 sigkill=2 event_uncommitted=1 event_committed=1 recovered=2 duplicate_commits=0"
    );
}
