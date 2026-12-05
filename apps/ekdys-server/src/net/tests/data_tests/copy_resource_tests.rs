//! Explicit resource observation for the existing encrypted-copy owner and actor.
//! This dedicated trusted fixture has 48 records / 3MiB. It does not change the
//! two-subject 4-record / 256KiB fixture used by the public mixed load profiles.

use super::*;
use crate::actor::CONTROL_REPLY_TIMEOUT;
use ekdys_core::{Consent, Host};
use ekdys_storage::{Compression, MAX_RECORD_BYTES, Store};
use nix::{
    errno::Errno,
    poll::{PollFd, PollFlags, PollTimeout, poll},
};
use std::os::fd::AsFd;

const COPY_RECORDS: u32 = 48;
const COPY_MARKER: &[u8] = b"EKDYS_SYNTHETIC_COPY_RESOURCE_RECORD";
const CHECKPOINT_MARKER: &str = "copy_resource_checkpoint";
const OBSERVATION_MARKER: &str = "copy_resource_observation";

struct CopyKey {
    root: Zeroizing<[u8; 32]>,
    sealed: SealedKey,
    hash: [u8; 32],
}

impl CopyKey {
    fn new(context: &Context) -> Self {
        let mut root = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(root.as_mut()).unwrap();
        let sealed = SealedKey::generate(Zeroizing::new(*root), context, 1).unwrap();
        let hash = sealed.hash();
        Self { root, sealed, hash }
    }

    fn open(&self, context: &Context) -> DataKey {
        SealedKey::open(
            self.sealed.as_bytes(),
            &self.hash,
            Zeroizing::new(*self.root),
            context,
            1,
        )
        .unwrap()
    }
}

struct CopyFixture {
    directory: PathBuf,
    context: Context,
    keys: [CopyKey; 3],
}

impl CopyFixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "ekdys-copy-resources-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed),
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        for name in ["source", "retained-copy", "actor-copy"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(directory.join(name))
                .unwrap();
        }
        let mut store_id = [0; 16];
        SystemRandom::new().fill(&mut store_id).unwrap();
        let context = Context::new(
            store_id,
            APPLICATION,
            "subject:copy-resource",
            Limits::new(
                COPY_RECORDS,
                u64::from(COPY_RECORDS) * MAX_RECORD_BYTES as u64,
            )
            .unwrap(),
        )
        .unwrap();
        let keys = std::array::from_fn(|_| CopyKey::new(&context));
        Self {
            directory,
            context,
            keys,
        }
    }

    fn path(&self, index: usize) -> PathBuf {
        self.directory
            .join(["source", "retained-copy", "actor-copy"][index])
            .join("records.db")
    }

    fn key(&self, index: usize) -> DataKey {
        self.keys[index].open(&self.context)
    }

    fn assert_encrypted(&self) {
        for index in 0..self.keys.len() {
            let directory = self.path(index).parent().unwrap().to_path_buf();
            assert_eq!(fs::metadata(&directory).unwrap().mode() & 0o777, 0o700);
            for item in fs::read_dir(directory).unwrap() {
                let path = item.unwrap().path();
                let metadata = fs::symlink_metadata(&path).unwrap();
                assert!(metadata.is_file());
                assert_eq!(metadata.mode() & 0o777, 0o600);
                assert_eq!(metadata.nlink(), 1);
                let ciphertext = fs::read(path).unwrap();
                assert!(!ciphertext.starts_with(b"SQLite format 3\0"));
                assert!(
                    !ciphertext
                        .windows(COPY_MARKER.len())
                        .any(|part| part == COPY_MARKER)
                );
                for key in &self.keys {
                    assert!(
                        !ciphertext
                            .windows(key.root.len())
                            .any(|part| part == key.root.as_slice())
                    );
                    let hex = Zeroizing::new(crate::encoding::encode_hex(key.root.as_slice()));
                    assert!(
                        !ciphertext
                            .windows(hex.len())
                            .any(|part| part == hex.as_bytes())
                    );
                }
            }
        }
    }
}

impl Drop for CopyFixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory)
            .expect("remove only the owned copy-resource fixture directory");
    }
}

fn identifier(index: u32) -> String {
    match index {
        0 => "subject:1".into(),
        1 => "subject:2".into(),
        _ => format!("reference:copy-{index}"),
    }
}

fn value(index: u32, base: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(base.to_vec());
    bytes[..COPY_MARKER.len()].copy_from_slice(COPY_MARKER);
    bytes[COPY_MARKER.len()..COPY_MARKER.len() + 4].copy_from_slice(&index.to_be_bytes());
    bytes
}

fn trusted_host() -> Host {
    let package = Package::read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/storage-js"),
    )
    .unwrap();
    let mut host = Host::new().unwrap();
    host.install(package.manifest().clone()).unwrap();
    for capability in [
        Capability::AppHandle,
        Capability::StorageRead,
        Capability::StorageWrite,
    ] {
        host.decide(
            APPLICATION,
            capability,
            Consent::Allow,
            Duration::from_secs(900),
        )
        .unwrap();
    }
    host.enable(APPLICATION).unwrap();
    host
}

/// The external sampler receives only a public phase and PID, measures while
/// this exact owner is held, then sends the one-byte phase number on stdin.
/// These pauses are excluded from copy/actor timing and are not production hooks.
fn rss_checkpoint(phase: &str, number: u8) {
    println!(
        "{CHECKPOINT_MARKER} {}",
        json!({"phase":phase,"number":number,"pid":std::process::id()})
    );
    io::stdout().flush().unwrap();
    let input = io::stdin();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("copy_resource_sampler_timeout");
        let mut descriptors = [PollFd::new(input.as_fd(), PollFlags::POLLIN)];
        match poll(&mut descriptors, PollTimeout::try_from(remaining).unwrap()) {
            Err(Errno::EINTR) => continue,
            Ok(0) => panic!("copy_resource_sampler_timeout"),
            Ok(_) => {
                assert!(
                    descriptors[0]
                        .revents()
                        .unwrap()
                        .contains(PollFlags::POLLIN),
                    "copy_resource_sampler_closed"
                );
                let mut ack = [0; 1];
                input.lock().read_exact(&mut ack).unwrap();
                assert_eq!(ack, [number], "copy_resource_sampler_wrong_phase");
                return;
            }
            Err(error) => panic!("copy_resource_sampler_poll_failed:{error}"),
        }
    }
}

fn send_probe(client: &mut DataClient) -> Instant {
    client.id += 1;
    let scheduled = Instant::now();
    client.socket.send(Message::Text(json!({"version":1,"kind":"data","id":client.id,
        "revision":client.snapshot["revision"],"inputRevision":client.snapshot["inputRevision"],
        "action":"record","value":json!({"operation":"read_range","expected":"1","offset":0,"length":8192}).to_string()
    }).to_string().into())).unwrap();
    scheduled
}

fn receive_probe(client: &mut DataClient, expected: &[u8], scheduled: Instant) -> u64 {
    let result = DataClient::read(&mut client.socket);
    let elapsed = u64::try_from(scheduled.elapsed().as_micros()).unwrap();
    assert_eq!(
        result,
        json!({"version":1,"kind":"data_result","id":client.id,
        "status":"range","operation":"read_range","revision":"1","totalBytes":MAX_RECORD_BYTES,
        "offset":0,"value":data_encoding::BASE64.encode(&expected[..8192])})
    );
    elapsed
}

fn recover(fixture: &CopyFixture, index: usize, base: &[u8]) {
    let mut fresh = engine(StartupAuthorization::AwaitingConsent);
    fresh
        .open_storage(
            &fixture.path(index),
            fixture.key(index),
            fixture.context.clone(),
        )
        .unwrap();
    assert_eq!(
        fresh.read_storage(&identifier(0)).err(),
        Some("plugin_disabled")
    );
    fresh.approve_application(Capability::AppHandle).unwrap();
    fresh.control("start app").unwrap();
    assert_eq!(
        fresh.read_storage(&identifier(0)).err(),
        Some("permission_denied")
    );
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        fresh.approve_application(capability).unwrap();
    }
    for record_index in 0..COPY_RECORDS {
        let record = fresh
            .read_storage(&identifier(record_index))
            .unwrap()
            .unwrap();
        assert_eq!(record.revision, 1);
        assert!(
            record.value.as_slice() == value(record_index, base).as_slice(),
            "copy_resource_recovered_body_mismatch"
        );
    }
    assert_eq!(
        fresh.write_storage("reference:overflow", None, b"", Compression::Disabled),
        Err("storage_quota_exceeded")
    );
    let last = COPY_RECORDS - 1;
    let mut changed = value(last, base);
    *changed.last_mut().unwrap() ^= 0xff;
    assert_eq!(
        fresh.write_storage(&identifier(last), Some(1), &changed, Compression::Disabled),
        Ok(2)
    );
    assert_eq!(
        fresh.write_storage(&identifier(last), Some(1), &changed, Compression::Disabled),
        Err("storage_revision_conflict")
    );
    let record = fresh.read_storage(&identifier(last)).unwrap().unwrap();
    assert_eq!(record.revision, 2);
    assert!(record.value.as_slice() == changed.as_slice());
    fresh.close_storage().unwrap();
}

#[test]
#[ignore = "explicit Release actor-copy and exact staged RSS observation; external sampler required"]
fn authenticated_wss_actor_copy_preserves_requests_and_reports_second_connection_resources() {
    if cfg!(debug_assertions) {
        panic!("copy_resource_requires_release");
    }
    let fixture = CopyFixture::new();
    let base = super::range_tests::binary_record();
    let host = trusted_host();
    let mut source = Store::create(
        &fixture.path(0),
        fixture.key(0),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    for index in 0..COPY_RECORDS {
        assert_eq!(
            source
                .begin_write(
                    &host,
                    &identifier(index),
                    None,
                    &value(index, &base),
                    Compression::Disabled
                )
                .unwrap()
                .commit(&host),
            Ok(1)
        );
    }
    assert_eq!(
        source
            .begin_write(
                &host,
                "reference:overflow",
                None,
                b"",
                Compression::Disabled
            )
            .err(),
        Some("storage_quota_exceeded")
    );
    rss_checkpoint("source_only", 1);
    let prepared = Instant::now();
    let pending = source
        .begin_copy(&host, &fixture.path(1), fixture.key(1), &|| false)
        .unwrap();
    let prepare_us = u64::try_from(prepared.elapsed().as_micros()).unwrap();
    rss_checkpoint("pending_copy_second_connection", 2);
    let committing = Instant::now();
    let mut target = pending.commit(&host).unwrap();
    target.close().unwrap();
    drop(target);
    let commit_close_us = u64::try_from(committing.elapsed().as_micros()).unwrap();
    rss_checkpoint("target_closed_source_retained", 3);
    source.close().unwrap();
    drop(source);
    drop(host);

    let mut initial = engine(StartupAuthorization::Approved);
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        initial.approve_application(capability).unwrap();
    }
    initial
        .open_storage(&fixture.path(0), fixture.key(0), fixture.context.clone())
        .unwrap();
    let server = DataServer::new(initial);
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    let before = server.metrics();
    let started = Instant::now();
    let deadline = started + CONTROL_REPLY_TIMEOUT;
    let (request, response) = Control::new(
        ControlAction::CopyStorage {
            path: fixture.path(2),
            key: fixture.key(2),
        },
        deadline,
    );
    assert!(server.control.try_send(request).is_ok());
    let completed = AtomicBool::new(false);
    let (copy_us, probes_us, queued_during_copy, receipt) = thread::scope(|scope| {
        let completed_ref = &completed;
        let finished = scope.spawn(move || {
            let receipt = response.wait().unwrap();
            let elapsed = u64::try_from(started.elapsed().as_micros()).unwrap();
            completed_ref.store(true, Ordering::Release);
            (elapsed, receipt)
        });
        // A real target name is created inside begin_copy. Do not hold the
        // actor or modify its cancellation observer to manufacture a delay.
        loop {
            match fs::symlink_metadata(fixture.path(2)) {
                Ok(metadata) => {
                    assert!(metadata.is_file());
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => panic!("copy_resource_target_observation_failed:{error}"),
            }
            assert!(
                !completed.load(Ordering::Acquire),
                "copy_resource_overlap_not_observed"
            );
            assert!(Instant::now() < deadline, "copy_resource_start_deadline");
            thread::sleep(Duration::from_micros(250));
        }
        let alice_started = send_probe(&mut alice);
        let bob_started = send_probe(&mut bob);
        let mut queued = false;
        while !completed.load(Ordering::Acquire) {
            if server.fixture.actor_metrics.snapshot().depth > 0 {
                queued = true;
                break;
            }
            assert!(Instant::now() < deadline, "copy_resource_queue_deadline");
            thread::sleep(Duration::from_micros(250));
        }
        let alice_us = receive_probe(&mut alice, &value(0, &base), alice_started);
        let bob_us = receive_probe(&mut bob, &value(1, &base), bob_started);
        let (copy_us, receipt) = finished.join().unwrap();
        (copy_us, [alice_us, bob_us], queued, receipt)
    });
    let after = server.metrics();
    println!(
        "{OBSERVATION_MARKER} {}",
        json!({"build":"release","trusted_fixture_records":COPY_RECORDS,
        "logical_bytes":u64::from(COPY_RECORDS)*MAX_RECORD_BYTES as u64,"public_subjects":2,
        "direct_prepare_us":prepare_us,"direct_commit_and_close_us":commit_close_us,
        "rss_scope":"external snapshots while the actual source / PendingCopy / closed target owner is held; sampler pauses excluded from direct timing; not isolated native-cache attribution",
        "actor_copy_enqueue_to_receipt_us":copy_us,"public_range_send_to_receipt_us":probes_us,
        "queued_public_request_during_copy":queued_during_copy,"copy_receipt":receipt,
        "actor_scope":"separate actual copy through original control queue, one source, temporary second encrypted connection, two real WSS reads; target creation observed without production hooks",
        "metrics_before":before,"metrics_after":after})
    );
    alice.close();
    bob.close();
    server.finish();
    for index in 0..fixture.keys.len() {
        recover(&fixture, index, &base);
    }
    fixture.assert_encrypted();
    println!(
        "{OBSERVATION_MARKER} {}",
        json!({"stage":"recovery","databases":3,
        "records_per_database":COPY_RECORDS,"fresh_owners":3,"fresh_grants":true,
        "exact_records":3*COPY_RECORDS,"cas_after_recovery":3,"stale_cas_rejected":3,
        "limits_unchanged":true})
    );
    // Preserve cleanup and complete recovery evidence before applying budgets.
    assert_eq!(receipt, "control_ok");
    assert!(queued_during_copy, "copy_resource_overlap_not_observed");
    assert!(copy_us <= u64::try_from(CONTROL_REPLY_TIMEOUT.as_micros()).unwrap());
    assert!(
        probes_us.iter().all(|elapsed| *elapsed <= 1_000_000),
        "copy_resource_public_request_exceeded_original_deadline"
    );
    assert_eq!(after["actor_queue"]["full"], before["actor_queue"]["full"]);
    assert_eq!(
        after["outbound_queue"]["full"],
        before["outbound_queue"]["full"]
    );
}
