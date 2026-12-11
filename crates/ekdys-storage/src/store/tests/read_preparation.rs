//! Reuse compiled read programs while every result retains its original checks.

use super::*;
use crate::{Compression, EventKey, MAX_READ_RANGE_BYTES, ReadRange};
use ring::digest::{SHA256, digest};
use std::time::Instant;

const OTHER: &str = "draft:other";
const MISSING: &str = "draft:missing";
const EVENT_VALUE: &[u8] = b"EKDYS_SYNTHETIC_PREPARED_EVENT";
const ITERATIONS: usize = 128;

fn expect_at(store: &mut Store, host: &Host, id: &str, revision: u64, value: &[u8]) {
    let record = store
        .begin_read(host, id)
        .unwrap()
        .finish(host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, revision);
    assert_eq!(record.value.as_slice(), value);
}

fn expect_range_at(store: &mut Store, host: &Host, id: &str, revision: u64, value: &[u8]) {
    let chunk = store
        .begin_read_range(host, id, ReadRange::new(Some(revision), 1, 7).unwrap())
        .unwrap()
        .finish(host)
        .unwrap()
        .unwrap();
    assert_eq!(chunk.revision, revision);
    assert_eq!(chunk.total_bytes, value.len());
    assert_eq!(chunk.offset, 1);
    assert_eq!(chunk.value.as_slice(), &value[1..8]);
}

fn renew_read_permission(host: &mut Host) {
    host.decide(
        PLUGIN,
        Capability::StorageRead,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    host.decide(
        PLUGIN,
        Capability::StorageRead,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    host.enable(PLUGIN).unwrap();
}

#[test]
fn cached_read_programs_keep_bindings_authorization_and_connection_lifetimes_separate() {
    let fixture = Fixture::new();
    let mut host = authorized_host();
    let mut store = fixture.create(&host);
    store.check_available(&host).unwrap();
    assert_eq!(write(&mut store, &host, None, ORIGINAL), 1);
    assert_eq!(
        store
            .begin_write(&host, OTHER, None, CANDIDATE, Compression::Disabled)
            .unwrap()
            .commit(&host)
            .unwrap(),
        2
    );
    let event = EventKey::new([1; 32], "subject:synthetic", [2; 16]).unwrap();
    let missing_event = EventKey::new([1; 32], "subject:synthetic", [3; 16]).unwrap();
    assert_eq!(
        store
            .begin_event_write(&host, &event, EVENT_VALUE)
            .unwrap()
            .commit(&host)
            .unwrap(),
        1
    );
    // SQLite authorizes SELECT during prepare/reprepare, not each execution.
    // The counter proves reuse while changing all bound record addresses.
    let preparations = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&preparations);
    store
        .connection
        .as_mut()
        .unwrap()
        .authorizer(Some(move |context: AuthContext<'_>| {
            if matches!(context.action, AuthAction::Select) {
                counted.fetch_add(1, Ordering::SeqCst);
            }
            Authorization::Allow
        }))
        .unwrap();
    for _ in 0..16 {
        for (id, revision, value) in [(RECORD, 1, ORIGINAL), (OTHER, 2, CANDIDATE)] {
            expect_at(&mut store, &host, id, revision, value);
            expect_range_at(&mut store, &host, id, revision, value);
        }
        let record = store
            .begin_event_read(&host, &event)
            .unwrap()
            .finish(&host)
            .unwrap()
            .unwrap();
        assert_eq!(record.revision, 1);
        assert_eq!(record.value.as_slice(), EVENT_VALUE);
        assert!(
            store
                .begin_event_read(&host, &missing_event)
                .unwrap()
                .finish(&host)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .begin_read(&host, MISSING)
                .unwrap()
                .finish(&host)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .begin_read_range(&host, MISSING, ReadRange::new(None, 0, 1).unwrap())
                .unwrap()
                .finish(&host)
                .unwrap()
                .is_none()
        );
        assert_eq!(preparations.load(Ordering::SeqCst), 3);
        store.check_available(&host).unwrap();
        assert_eq!(preparations.load(Ordering::SeqCst), 3);
    }
    RejectedTransactions::remove(store.connection.as_mut().unwrap());

    // Reusing programs must observe a later write and its new revision.
    assert_eq!(write(&mut store, &host, Some(1), RECOVERED), 2);
    expect_at(&mut store, &host, RECORD, 2, RECOVERED);
    expect_at(&mut store, &host, OTHER, 2, CANDIDATE);
    expect_range_at(&mut store, &host, RECORD, 2, RECOVERED);
    assert_eq!(
        store
            .begin_read_range(&host, RECORD, ReadRange::new(Some(1), 0, 1).unwrap())
            .err(),
        Some("storage_revision_conflict")
    );

    let pending = store.begin_read(&host, RECORD).unwrap();
    renew_read_permission(&mut host);
    assert_eq!(pending.finish(&host).err(), Some("stale_ticket"));
    let pending = store
        .begin_read_range(&host, RECORD, ReadRange::new(Some(2), 0, 1).unwrap())
        .unwrap();
    renew_read_permission(&mut host);
    assert_eq!(pending.finish(&host).err(), Some("stale_ticket"));
    expect_at(&mut store, &host, RECORD, 2, RECOVERED);

    // Native lock/close must finalize cached programs and release the original
    // connection. Reopening owns new programs and checks the new Host identity.
    store.lock().unwrap();
    assert_eq!(store.check_available(&host), Err("storage_locked"));
    store.unlock(fixture.key(), &host).unwrap();
    store.check_available(&host).unwrap();
    expect_range_at(&mut store, &host, OTHER, 2, CANDIDATE);
    store.close().unwrap();
    assert_eq!(store.check_available(&host), Err("storage_unavailable"));
    drop(store);
    let fresh_host = authorized_host();
    let mut reopened = fixture.open(&fresh_host);
    assert_eq!(reopened.check_available(&host), Err("storage_wrong_host"));
    reopened.check_available(&fresh_host).unwrap();
    assert_eq!(
        reopened.begin_read(&host, RECORD).err(),
        Some("storage_wrong_host")
    );
    expect_at(&mut reopened, &fresh_host, RECORD, 2, RECOVERED);
    expect_range_at(&mut reopened, &fresh_host, OTHER, 2, CANDIDATE);
    reopened.close().unwrap();
}

fn deny_select(connection: &mut Connection) {
    connection
        .authorizer(Some(|context: AuthContext<'_>| {
            if matches!(context.action, AuthAction::Select) {
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }))
        .unwrap();
}

#[test]
fn read_preparation_failures_preserve_record_error_and_retire_the_owner() {
    for stage in ["record", "range", "revision"] {
        let fixture = Fixture::new();
        let host = authorized_host();
        let mut store = fixture.create(&host);
        write(&mut store, &host, None, ORIGINAL);
        let failure = if stage == "revision" {
            let pending = store.begin_read(&host, RECORD).unwrap();
            deny_select(pending.store.connection.as_mut().unwrap());
            pending.finish(&host).err()
        } else {
            deny_select(store.connection.as_mut().unwrap());
            if stage == "record" {
                store.begin_read(&host, RECORD).err()
            } else {
                store
                    .begin_read_range(&host, RECORD, ReadRange::new(None, 0, 1).unwrap())
                    .err()
            }
        };
        assert_eq!(failure, Some("storage_record_failed"), "{stage}");
        assert!(matches!(store.state, State::Retired), "{stage}");
        assert_eq!(
            store.begin_read(&host, RECORD).err(),
            Some("storage_unavailable"),
            "{stage}"
        );
        RejectedTransactions::remove(store.connection.as_mut().unwrap());
        store.close().unwrap();
        drop(store);
        let mut reopened = fixture.open(&host);
        expect_at(&mut reopened, &host, RECORD, 1, ORIGINAL);
        reopened.close().unwrap();
    }
}

fn nanos(started: Instant) -> u64 {
    started.elapsed().as_nanos().try_into().unwrap()
}

#[test]
#[ignore = "opt-in fixed 128-sample SQLCipher read comparison with all first samples retained"]
fn sqlcipher_read_preparation_cost() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let mut raw = Zeroizing::new(Vec::with_capacity(MAX_RECORD_BYTES));
    for counter in 0..MAX_RECORD_BYTES / 32 {
        let mut input = b"Ekdys synthetic read preparation cost\0".to_vec();
        input.extend_from_slice(&(counter as u32).to_be_bytes());
        raw.extend_from_slice(digest(&SHA256, &input).as_ref());
    }
    let repeated = Zeroizing::new(vec![b'x'; MAX_RECORD_BYTES]);
    for (id, value, compression) in [
        (RECORD, raw.as_slice(), Compression::Disabled),
        (OTHER, repeated.as_slice(), Compression::IfSmaller),
    ] {
        assert_eq!(
            store
                .begin_write(&host, id, None, value, compression)
                .unwrap()
                .commit(&host)
                .unwrap(),
            1
        );
    }
    let event = EventKey::new([1; 32], "subject:synthetic", [2; 16]).unwrap();
    store
        .begin_event_write(&host, &event, EVENT_VALUE)
        .unwrap()
        .commit(&host)
        .unwrap();
    let mut cases = Vec::new();
    // No read warmup: each array contains its first call and every later call.
    for (id, value) in [(RECORD, raw.as_slice()), (OTHER, repeated.as_slice())] {
        let mut full_ns = Vec::with_capacity(ITERATIONS);
        let mut range_ns = Vec::with_capacity(ITERATIONS);
        for iteration in 0..ITERATIONS {
            let started = Instant::now();
            let record = store
                .begin_read(&host, id)
                .unwrap()
                .finish(&host)
                .unwrap()
                .unwrap();
            full_ns.push(nanos(started));
            assert_eq!(record.revision, 1);
            assert_eq!(record.value.as_slice(), value);
            let offset = (iteration % (value.len() / MAX_READ_RANGE_BYTES)) * MAX_READ_RANGE_BYTES;
            let started = Instant::now();
            let chunk = store
                .begin_read_range(
                    &host,
                    id,
                    ReadRange::new(Some(1), offset, MAX_READ_RANGE_BYTES).unwrap(),
                )
                .unwrap()
                .finish(&host)
                .unwrap()
                .unwrap();
            range_ns.push(nanos(started));
            assert_eq!(chunk.revision, 1);
            assert_eq!(chunk.total_bytes, value.len());
            assert_eq!(chunk.offset, offset);
            assert_eq!(
                chunk.value.as_slice(),
                &value[offset..offset + MAX_READ_RANGE_BYTES]
            );
        }
        cases.push(format!(
            "{{\"record\":\"{id}\",\"logical_bytes\":{},\"full_read_finish_ns\":{full_ns:?},\"range_read_finish_ns\":{range_ns:?}}}",
            value.len()
        ));
    }
    let mut event_ns = Vec::with_capacity(ITERATIONS);
    let mut missing_ns = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS {
        let started = Instant::now();
        let record = store
            .begin_event_read(&host, &event)
            .unwrap()
            .finish(&host)
            .unwrap()
            .unwrap();
        event_ns.push(nanos(started));
        assert_eq!(record.revision, 1);
        assert_eq!(record.value.as_slice(), EVENT_VALUE);
        let started = Instant::now();
        let missing = store
            .begin_read(&host, MISSING)
            .unwrap()
            .finish(&host)
            .unwrap();
        missing_ns.push(nanos(started));
        assert!(missing.is_none());
    }
    store.close().unwrap();
    println!(
        "sqlcipher_read_preparation_cost {{\"iterations_per_case\":{ITERATIONS},\"records\":[{}],\"event_read_finish_ns\":{event_ns:?},\"missing_read_finish_ns\":{missing_ns:?},\"build\":\"{}\"}}",
        cases.join(","),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
}

#[test]
fn borrowed_record_rechecks_original_grant_and_discards_result_after_source_failure() {
    use std::cell::Cell;
    struct Dropped<'a>(&'a Cell<usize>);
    impl Drop for Dropped<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let fixture = Fixture::new();
    let mut host = authorized_host();
    let mut store = fixture.create(&host);
    write(&mut store, &host, None, ORIGINAL);
    let pending = store.begin_read(&host, RECORD).unwrap();
    host.decide(
        PLUGIN,
        Capability::StorageRead,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    let called = Cell::new(false);
    assert!(
        pending
            .with_record(&host, |_| {
                called.set(true);
            })
            .is_err()
    );
    assert!(!called.get());
    host.decide(
        PLUGIN,
        Capability::StorageRead,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    host.enable(PLUGIN).unwrap();
    let dropped = Cell::new(0);
    let original = fixture.directory.join("records.db");
    let moved = fixture.directory.join("preserved.db");
    let result = store
        .begin_read(&host, RECORD)
        .unwrap()
        .with_record(&host, |record| {
            assert_eq!(record.unwrap().value.as_slice(), ORIGINAL);
            fs::rename(&original, &moved).unwrap();
            Dropped(&dropped)
        });
    assert!(result.is_err());
    assert_eq!(dropped.get(), 1);
    fs::rename(&moved, &original).unwrap();
    assert_eq!(store.check_available(&host), Err("storage_unavailable"));
    store.close().unwrap();
    drop(store);
    let mut recovered = fixture.open(&host);
    let value = recovered
        .begin_read(&host, RECORD)
        .unwrap()
        .with_record(&host, |record| record.unwrap().value.len())
        .unwrap();
    assert_eq!(value, ORIGINAL.len());
    recovered.close().unwrap();
}
