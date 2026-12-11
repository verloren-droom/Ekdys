//! Real encrypted byte ranges, fixed revisions and original read ownership.

use super::*;
use crate::{MAX_READ_RANGE_BYTES, ReadRange, RecordChunk};
use std::os::unix::fs::OpenOptionsExt;

fn read_range(
    store: &mut Store,
    host: &Host,
    expected: Option<u64>,
    offset: usize,
    length: usize,
) -> crate::Result<Option<RecordChunk>> {
    store
        .begin_read_range(host, RECORD, ReadRange::new(expected, offset, length)?)?
        .finish(host)
}

#[test]
fn complete_binary_ranges_pin_a_revision_and_recover_after_invalid_or_stale_requests() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let original: Vec<u8> = (0..MAX_RECORD_BYTES)
        .map(|index| (index.wrapping_mul(17) ^ (index / 251)) as u8)
        .collect();
    assert_eq!(write(&mut store, &host, None, &original), 1);
    let usage = store.usage;
    for (expected, offset, length) in [
        (None, 1, 1),
        (Some(0), 0, 1),
        (Some(i64::MAX as u64 + 1), 0, 1),
        (Some(u64::MAX), 0, 1),
        (Some(1), MAX_RECORD_BYTES + 1, 1),
        (Some(1), usize::MAX, 1),
        (None, 0, 0),
        (None, 0, MAX_READ_RANGE_BYTES + 1),
        (None, 0, usize::MAX),
    ] {
        assert_eq!(
            ReadRange::new(expected, offset, length),
            Err("storage_invalid_input")
        );
    }
    for record_id in ["", "Invalid", "!reserved"] {
        assert_eq!(
            store
                .begin_read_range(&host, record_id, ReadRange::new(None, 0, 1).unwrap())
                .err(),
            Some("storage_invalid_input")
        );
    }
    assert!(matches!(store.state, State::Ready));
    let mut assembled = Zeroizing::new(Vec::with_capacity(original.len()));
    for offset in (0..original.len()).step_by(MAX_READ_RANGE_BYTES) {
        let chunk = read_range(
            &mut store,
            &host,
            (offset > 0).then_some(1),
            offset,
            MAX_READ_RANGE_BYTES,
        )
        .unwrap()
        .unwrap();
        assert_eq!(chunk.revision, 1);
        assert_eq!(chunk.total_bytes, MAX_RECORD_BYTES);
        assert_eq!(chunk.offset, offset);
        assert_eq!(chunk.value.len(), MAX_READ_RANGE_BYTES);
        assert_eq!(
            chunk.value.as_slice(),
            &original[offset..offset + chunk.value.len()]
        );
        assembled.extend_from_slice(&chunk.value);
    }
    assert_eq!(assembled.as_slice(), original.as_slice());
    assert!(store.usage == usage);
    let end = read_range(&mut store, &host, Some(1), original.len(), 1)
        .unwrap()
        .unwrap();
    assert_eq!(end.total_bytes, MAX_RECORD_BYTES);
    assert!(end.value.is_empty());
    expect_record(&mut store, &host, 1, &original);

    assert_eq!(write(&mut store, &host, Some(1), RECOVERED), 2);
    assert_eq!(
        read_range(&mut store, &host, Some(1), MAX_READ_RANGE_BYTES, 1).err(),
        Some("storage_revision_conflict")
    );
    assert_eq!(
        read_range(&mut store, &host, Some(2), RECOVERED.len() + 1, 1).err(),
        Some("storage_invalid_input")
    );
    assert!(matches!(store.state, State::Ready));
    let recovered = read_range(&mut store, &host, None, 0, MAX_READ_RANGE_BYTES)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.revision, 2);
    assert_eq!(recovered.total_bytes, RECOVERED.len());
    assert_eq!(recovered.value.as_slice(), RECOVERED);
    store.close().unwrap();
    drop(store);
    let mut reopened = fixture.open(&host);
    let recovered = read_range(&mut reopened, &host, Some(2), 1, 3)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.value.as_slice(), &RECOVERED[1..4]);
    reopened.close().unwrap();
}

#[test]
fn missing_empty_and_end_ranges_remain_distinct_and_do_not_retire_a_healthy_owner() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    assert!(read_range(&mut store, &host, None, 0, 1).unwrap().is_none());
    for (expected, offset) in [(Some(1), 0), (Some(1), 1)] {
        assert_eq!(
            read_range(&mut store, &host, expected, offset, 1).err(),
            Some("storage_revision_conflict")
        );
    }
    assert_eq!(write(&mut store, &host, None, b""), 1);
    let empty = read_range(&mut store, &host, None, 0, MAX_READ_RANGE_BYTES)
        .unwrap()
        .unwrap();
    assert_eq!(empty.revision, 1);
    assert_eq!(empty.total_bytes, 0);
    assert_eq!(empty.offset, 0);
    assert!(empty.value.is_empty());
    assert_eq!(
        read_range(&mut store, &host, Some(1), 1, 1).err(),
        Some("storage_invalid_input")
    );
    assert_eq!(write(&mut store, &host, Some(1), ORIGINAL), 2);
    let end = read_range(&mut store, &host, Some(2), ORIGINAL.len(), 1)
        .unwrap()
        .unwrap();
    assert_eq!(end.total_bytes, ORIGINAL.len());
    assert_eq!(end.offset, ORIGINAL.len());
    assert!(end.value.is_empty());
    assert!(matches!(store.state, State::Ready));
    expect_record(&mut store, &host, 2, ORIGINAL);
    store.close().unwrap();
}

#[test]
fn range_delivery_uses_original_host_tickets_and_new_approval_never_revives_old_work() {
    let fixture = Fixture::new();
    let mut host = authorized_host();
    let foreign = authorized_host();
    let mut store = fixture.create(&host);
    assert_eq!(write(&mut store, &host, None, ORIGINAL), 1);
    let range = ReadRange::new(None, 0, 8).unwrap();
    assert_eq!(
        store.begin_read_range(&foreign, RECORD, range).err(),
        Some("storage_wrong_host")
    );
    let pending = store.begin_read_range(&host, RECORD, range).unwrap();
    assert_eq!(pending.finish(&foreign).err(), Some("storage_wrong_host"));
    assert!(matches!(store.state, State::Ready));
    let pending = store.begin_read_range(&host, RECORD, range).unwrap();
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
    assert_eq!(pending.finish(&host).err(), Some("stale_ticket"));
    let fresh = read_range(&mut store, &host, Some(1), 0, 8)
        .unwrap()
        .unwrap();
    assert_eq!(fresh.value.as_slice(), &ORIGINAL[..8]);
    assert!(matches!(store.state, State::Ready));
    store.close().unwrap();
}

#[test]
fn a_replaced_location_blocks_pending_delivery_and_requires_a_fresh_store() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    assert_eq!(write(&mut store, &host, None, ORIGINAL), 1);
    let pending = store
        .begin_read_range(&host, RECORD, ReadRange::new(None, 0, 8).unwrap())
        .unwrap();
    let database = fixture.directory.join("records.db");
    let saved = fixture.directory.join("saved.db");
    fs::rename(&database, &saved).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&database)
        .unwrap();
    let rejected = pending.finish(&host).err();
    fs::remove_file(&database).unwrap();
    fs::rename(saved, database).unwrap();
    assert_eq!(rejected, Some("storage_invalid_target"));
    assert!(matches!(store.state, State::Retired));
    assert_eq!(
        read_range(&mut store, &host, None, 0, 8).err(),
        Some("storage_unavailable")
    );
    store.close().unwrap();
    drop(store);
    let mut fresh = fixture.open(&host);
    let recovered = read_range(&mut fresh, &host, Some(1), 0, 8)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.value.as_slice(), &ORIGINAL[..8]);
    fresh.close().unwrap();
}

#[test]
fn malformed_native_rows_and_query_failure_retire_the_owner_without_delivering_a_slice() {
    for malformed in [
        "zero revision",
        "future revision",
        "empty",
        "short header",
        "header length",
        "oversize",
        "text",
        "null",
        "query",
    ] {
        let fixture = Fixture::new();
        let host = authorized_host();
        let mut store = fixture.create(&host);
        assert_eq!(write(&mut store, &host, None, ORIGINAL), 1);
        let future_revision = store.usage.revision.checked_add(1).unwrap();
        let connection = store.connection.as_ref().unwrap();
        connection
            .execute_batch("DROP TABLE ekdys_records")
            .unwrap();
        if malformed != "query" {
            connection
                .execute_batch(
                    "CREATE TABLE ekdys_records(record_id TEXT PRIMARY KEY,revision INTEGER,value)",
                )
                .unwrap();
            if malformed == "text" {
                connection
                    .execute(
                        "INSERT INTO ekdys_records VALUES(?1,1,?2)",
                        params![RECORD, "not a blob"],
                    )
                    .unwrap();
            } else if malformed == "null" {
                connection
                    .execute("INSERT INTO ekdys_records VALUES(?1,1,NULL)", [RECORD])
                    .unwrap();
            } else {
                let revision = if malformed == "zero revision" {
                    0
                } else if malformed == "future revision" {
                    future_revision
                } else {
                    1
                };
                let value = match malformed {
                    "empty" => Vec::new(),
                    "short header" => vec![0; ENCODED_HEADER_BYTES - 1],
                    "oversize" => vec![0; ekdys_protection::MAX_ENCODED_BYTES + 1],
                    _ => {
                        let mut value = codec::encode(ORIGINAL, Compression::Disabled)
                            .unwrap()
                            .to_vec();
                        if malformed == "header length" {
                            value[6..ENCODED_HEADER_BYTES]
                                .copy_from_slice(&(ORIGINAL.len() as u32 + 1).to_be_bytes());
                        }
                        value
                    }
                };
                connection
                    .execute(
                        "INSERT INTO ekdys_records VALUES(?1,?2,?3)",
                        params![RECORD, revision, value],
                    )
                    .unwrap();
            }
        }
        assert_eq!(
            read_range(&mut store, &host, None, 0, 8).err(),
            Some("storage_record_failed"),
            "malformed native row: {malformed}"
        );
        assert!(matches!(store.state, State::Retired));
        assert_eq!(
            read_range(&mut store, &host, None, 0, 8).err(),
            Some("storage_unavailable")
        );
        store.close().unwrap();
    }
}
