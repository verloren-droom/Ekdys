//! Actual SQLCipher records retain plaintext quotas and final authorization.

use super::*;
use crate::{EventKey, MAX_READ_RANGE_BYTES, ReadRange};

fn compressed_write(
    store: &mut Store,
    host: &Host,
    id: &str,
    expected: Option<u64>,
    value: &[u8],
) -> u64 {
    store
        .begin_write(host, id, expected, value, Compression::IfSmaller)
        .unwrap()
        .commit(host)
        .unwrap()
}

fn encoded(store: &Store, id: &str) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(
        store
            .connection()
            .unwrap()
            .query_row(
                "SELECT value FROM ekdys_records WHERE record_id=?1",
                [id],
                |row| row.get(0),
            )
            .unwrap(),
    )
}

fn target(fixture: &Fixture, name: &str) -> PathBuf {
    let directory = fixture.directory.join(name);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .unwrap();
    directory.join("records.db")
}

fn assert_ranges(store: &mut Store, host: &Host, revision: u64, value: &[u8]) {
    for offset in (0..value.len().max(1)).step_by(MAX_READ_RANGE_BYTES) {
        let range = ReadRange::new(
            (offset > 0).then_some(revision),
            offset,
            MAX_READ_RANGE_BYTES,
        )
        .unwrap();
        let chunk = store
            .begin_read_range(host, RECORD, range)
            .unwrap()
            .finish(host)
            .unwrap()
            .unwrap();
        assert_eq!(chunk.revision, revision);
        assert_eq!(chunk.total_bytes, value.len());
        assert_eq!(chunk.offset, offset);
        assert!(
            chunk.value.as_slice()
                == &value[offset..value.len().min(offset + MAX_READ_RANGE_BYTES)],
            "compressed_range_mismatch"
        );
        assert!(chunk.value.capacity() <= MAX_READ_RANGE_BYTES);
    }
}

#[test]
fn compressed_and_raw_records_round_trip_full_boundaries_ranges_and_fresh_open() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let mut random = 0x4c32_b107_92ad_73f5_u64;
    let binary: Vec<u8> = (0..MAX_RECORD_BYTES)
        .map(|_| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random as u8
        })
        .collect();
    let values = [
        vec![],
        vec![0xff],
        binary[..128].to_vec(),
        binary,
        vec![b'x'; MAX_RECORD_BYTES],
    ];
    let mut revision = 0;
    for compression in [Compression::Disabled, Compression::IfSmaller] {
        for (index, value) in values.iter().enumerate() {
            revision = store
                .begin_write(
                    &host,
                    RECORD,
                    (revision > 0).then_some(revision),
                    value,
                    compression,
                )
                .unwrap()
                .commit(&host)
                .unwrap();
            let bytes = encoded(&store, RECORD);
            let header = codec::validate(&bytes).unwrap();
            assert_eq!(header.original_bytes(), value.len());
            assert_eq!(
                header.is_compressed(),
                compression == Compression::IfSmaller && index == 4
            );
            assert_eq!(store.usage.bytes, value.len() as i64);
            expect_record(&mut store, &host, revision, value);
            assert_ranges(&mut store, &host, revision, value);
        }
    }
    let expected_encoding = encoded(&store, RECORD);
    store.close().unwrap();
    drop(store);
    let mut reopened = fixture.open(&host);
    assert!(encoded(&reopened, RECORD).as_slice() == expected_encoding.as_slice());
    expect_record(&mut reopened, &host, revision, values.last().unwrap());
    assert_ranges(&mut reopened, &host, revision, values.last().unwrap());
    reopened.close().unwrap();
}

#[test]
fn compression_never_reduces_logical_quotas_and_events_share_the_same_budget() {
    let mut fixture = Fixture::new();
    fixture.context = Context::new(
        *fixture.context.store_id(),
        PLUGIN,
        fixture.context.namespace(),
        Limits::new(4, MAX_RECORD_BYTES as u64).unwrap(),
    )
    .unwrap();
    fixture.sealed_key = SealedKey::generate(
        Zeroizing::new(*fixture.wrapping_root),
        &fixture.context,
        KEY_EPOCH,
    )
    .unwrap();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let full = vec![b'x'; MAX_RECORD_BYTES];
    assert_eq!(compressed_write(&mut store, &host, RECORD, None, &full), 1);
    assert!(encoded(&store, RECORD).len() < MAX_RECORD_BYTES);
    let usage = store.usage;
    let event = EventKey::new([1; 32], "subject:1", [2; 16]).unwrap();
    assert_eq!(
        store
            .begin_write(&host, "other", None, b"a", Compression::IfSmaller)
            .err(),
        Some("storage_quota_exceeded")
    );
    assert_eq!(
        store.begin_event_write(&host, &event, b"a").err(),
        Some("storage_quota_exceeded")
    );
    assert_eq!(
        store
            .begin_write(&host, RECORD, None, b"a", Compression::IfSmaller)
            .err(),
        Some("storage_revision_conflict")
    );
    assert!(store.usage == usage);
    expect_record(&mut store, &host, 1, &full);
    assert_eq!(
        compressed_write(&mut store, &host, RECORD, Some(1), b"a"),
        2
    );
    assert_eq!(
        store
            .begin_event_write(&host, &event, b"event")
            .unwrap()
            .commit(&host),
        Ok(1)
    );
    assert_eq!(store.usage.bytes, 6);
    let event_record = store
        .begin_event_read(&host, &event)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(event_record.value.as_slice(), b"event");
    assert_eq!(
        compressed_write(
            &mut store,
            &host,
            RECORD,
            Some(2),
            &full[..MAX_RECORD_BYTES - 5]
        ),
        3
    );
    assert_eq!(store.usage.bytes, MAX_RECORD_BYTES as i64);
    store.close().unwrap();
}

#[test]
fn compressed_candidates_remain_bound_to_original_authorization_and_explicit_rollback() {
    let fixture = Fixture::new();
    let mut host = authorized_host();
    let mut store = fixture.create(&host);
    let original = vec![b'x'; MAX_RECORD_BYTES];
    compressed_write(&mut store, &host, RECORD, None, &original);
    let pending = store
        .begin_read_range(&host, RECORD, ReadRange::new(None, 0, 8192).unwrap())
        .unwrap();
    host.decide(
        PLUGIN,
        Capability::StorageRead,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    assert_eq!(pending.finish(&host).err(), Some("stale_ticket"));
    let pending = store
        .begin_write(&host, RECORD, Some(1), b"different", Compression::IfSmaller)
        .unwrap();
    host.decide(
        PLUGIN,
        Capability::StorageWrite,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    assert_eq!(pending.commit(&host), Err("stale_ticket"));
    host.decide(
        PLUGIN,
        Capability::StorageWrite,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    host.enable(PLUGIN).unwrap();
    assert!(matches!(store.state, State::Ready));
    expect_record(&mut store, &host, 1, &original);
    store
        .begin_write(&host, RECORD, Some(1), b"cancelled", Compression::IfSmaller)
        .unwrap()
        .cancel()
        .unwrap();
    expect_record(&mut store, &host, 1, &original);
    assert_eq!(
        compressed_write(&mut store, &host, RECORD, Some(1), RECOVERED),
        2
    );
    expect_record(&mut store, &host, 2, RECOVERED);
    store.close().unwrap();
}

#[test]
fn compressed_copy_backup_and_handoff_preserve_exact_encoding_and_logical_usage() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.create(&host);
    let value = vec![b'x'; MAX_RECORD_BYTES];
    compressed_write(&mut source, &host, RECORD, None, &value);
    source
        .begin_event_write(
            &host,
            &EventKey::new([1; 32], "subject:1", [2; 16]).unwrap(),
            b"event",
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    let original = encoded(&source, RECORD);
    let usage = source.usage;
    let copy_path = target(&fixture, "copy");
    let mut copied = source
        .begin_copy(&host, &copy_path, fixture.key(), &|| false)
        .unwrap()
        .commit(&host)
        .unwrap();
    assert!(copied.usage == usage);
    assert!(encoded(&copied, RECORD).as_slice() == original.as_slice());
    expect_record(&mut copied, &host, 1, &value);
    copied.close().unwrap();
    drop(copied);
    let backup_path = target(&fixture, "backup");
    let receipt = source
        .begin_copy(&host, &backup_path, fixture.key(), &|| false)
        .unwrap()
        .commit_backup(&host)
        .unwrap();
    assert!(receipt.bytes() > 0);
    let mut recovered =
        Store::open(&backup_path, fixture.key(), fixture.context.clone(), &host).unwrap();
    assert!(recovered.usage == usage);
    assert!(encoded(&recovered, RECORD).as_slice() == original.as_slice());
    assert_ranges(&mut recovered, &host, 1, &value);
    recovered.close().unwrap();
    drop(recovered);
    source
        .begin_handoff(&host, &copy_path, fixture.key(), &|| false)
        .unwrap()
        .commit(&host)
        .unwrap();
    assert!(matches!(source.state, State::Retired));
    source.close().unwrap();
    drop(source);
    let mut selected =
        Store::open(&copy_path, fixture.key(), fixture.context.clone(), &host).unwrap();
    assert!(selected.usage == usage);
    assert_eq!(
        compressed_write(&mut selected, &host, RECORD, Some(1), RECOVERED),
        2
    );
    selected.close().unwrap();
}

fn corrupt_block() -> Vec<u8> {
    // Structurally bounded, but the LZ4 match at offset zero is invalid.
    vec![1, 1, 0, 0, 0, 32, 0, 0, 0, 3, 0, 0, 0]
}

fn replace_encoded(store: &Store, value: &[u8]) {
    store
        .connection()
        .unwrap()
        .execute(
            "UPDATE ekdys_records SET value=?1 WHERE record_id=?2",
            params![value, RECORD],
        )
        .unwrap();
}

#[test]
fn malformed_authenticated_compressed_sources_fail_closed_in_reads_writes_open_and_copy() {
    for operation in ["read", "range", "write", "open", "copy"] {
        let fixture = Fixture::new();
        let host = authorized_host();
        let mut store = fixture.create(&host);
        compressed_write(&mut store, &host, RECORD, None, &[b'x'; 32]);
        replace_encoded(&store, &corrupt_block());
        let failure = match operation {
            "read" => store.begin_read(&host, RECORD).err(),
            "range" => store
                .begin_read_range(&host, RECORD, ReadRange::new(None, 0, 8).unwrap())
                .err(),
            "write" => store
                .begin_write(&host, RECORD, Some(1), b"new", Compression::Disabled)
                .err(),
            "copy" => store
                .begin_copy(&host, &target(&fixture, "bad-copy"), fixture.key(), &|| {
                    false
                })
                .err(),
            "open" => {
                store.close().unwrap();
                drop(store);
                assert_eq!(
                    Store::open(
                        &fixture.directory.join("records.db"),
                        fixture.key(),
                        fixture.context.clone(),
                        &host
                    )
                    .err(),
                    Some("storage_record_failed")
                );
                continue;
            }
            _ => unreachable!(),
        };
        assert_eq!(failure, Some("storage_record_failed"), "{operation}");
        assert!(matches!(store.state, State::Retired));
        store.close().unwrap();
    }
}

#[test]
fn bad_handoff_target_does_not_retire_or_change_a_healthy_compressed_source() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.create(&host);
    compressed_write(&mut source, &host, RECORD, None, &[b'x'; 32]);
    let path = target(&fixture, "damaged-target");
    let mut copy = source
        .begin_copy(&host, &path, fixture.key(), &|| false)
        .unwrap()
        .commit(&host)
        .unwrap();
    replace_encoded(&copy, &corrupt_block());
    copy.close().unwrap();
    drop(copy);
    assert_eq!(
        source
            .begin_handoff(&host, &path, fixture.key(), &|| false)
            .err(),
        Some("storage_record_failed")
    );
    assert!(matches!(source.state, State::Ready));
    expect_record(&mut source, &host, 1, &[b'x'; 32]);
    assert_eq!(
        compressed_write(&mut source, &host, RECORD, Some(1), RECOVERED),
        2
    );
    source.close().unwrap();
}
