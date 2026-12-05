//! Explicit opt-in measurements through the real SQLCipher owner, not the codec alone.

use super::*;
use crate::{Compression, ReadRange};
use ring::digest::{SHA256, digest};
use std::time::Instant;

const ITERATIONS: usize = 128;

fn high_entropy() -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_RECORD_BYTES));
    for counter in 0..MAX_RECORD_BYTES / 32 {
        let mut input = b"Ekdys synthetic compression cost\0".to_vec();
        input.extend_from_slice(&(counter as u32).to_be_bytes());
        bytes.extend_from_slice(digest(&SHA256, &input).as_ref());
    }
    bytes
}

fn nanos(start: Instant) -> u64 {
    start.elapsed().as_nanos().try_into().unwrap()
}

#[test]
#[ignore = "opt-in SQLCipher cost comparison in four separately observed processes"]
fn sqlcipher_compression_cost() {
    let strategy = std::env::var("EKDYS_STORAGE_COMPRESSION_COST").unwrap();
    let compression = match strategy.as_str() {
        "disabled" => Compression::Disabled,
        "if-smaller" => Compression::IfSmaller,
        _ => panic!("explicit_compression_cost_strategy_required"),
    };
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let cases = [
        ("small", Zeroizing::new((0..128).collect::<Vec<u8>>())),
        ("high-entropy", high_entropy()),
        ("repeated", Zeroizing::new(vec![b'x'; MAX_RECORD_BYTES])),
    ];
    let mut records = Vec::new();
    for (id, value) in &cases {
        let mut revision = None;
        let mut write_ns = Vec::with_capacity(ITERATIONS);
        let mut read_ns = Vec::with_capacity(ITERATIONS);
        let mut ranges_ns = Vec::with_capacity(ITERATIONS);
        for _ in 0..ITERATIONS {
            let started = Instant::now();
            let committed = store
                .begin_write(&host, id, revision, value, compression)
                .unwrap()
                .commit(&host)
                .unwrap();
            assert_eq!(committed, revision.unwrap_or(0) + 1);
            write_ns.push(nanos(started));
            revision = Some(committed);

            let started = Instant::now();
            let record = store
                .begin_read(&host, id)
                .unwrap()
                .finish(&host)
                .unwrap()
                .unwrap();
            assert_eq!(record.revision, committed);
            assert!(
                record.value.as_slice() == value.as_slice(),
                "cost_read_mismatch"
            );
            drop(record);
            read_ns.push(nanos(started));

            let started = Instant::now();
            for offset in (0..value.len()).step_by(8192) {
                let range = ReadRange::new(Some(committed), offset, 8192).unwrap();
                let record = store
                    .begin_read_range(&host, id, range)
                    .unwrap()
                    .finish(&host)
                    .unwrap()
                    .unwrap();
                assert_eq!(record.revision, committed);
                assert_eq!(record.total_bytes, value.len());
                assert_eq!(record.offset, offset);
                assert!(
                    record.value.as_slice() == &value[offset..value.len().min(offset + 8192)],
                    "cost_range_mismatch"
                );
            }
            ranges_ns.push(nanos(started));
        }
        let encoded_bytes: i64 = store
            .connection()
            .unwrap()
            .query_row(
                "SELECT length(value) FROM ekdys_records WHERE record_id=?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        let expected_compressed = compression == Compression::IfSmaller && *id == "repeated";
        assert_eq!(encoded_bytes < value.len() as i64, expected_compressed);
        if !expected_compressed {
            assert_eq!(
                encoded_bytes,
                (value.len() + ekdys_protection::ENCODED_HEADER_BYTES) as i64
            );
        }
        records.push(format!(
            "{{\"case\":\"{id}\",\"logical_bytes\":{},\"encoded_bytes\":{encoded_bytes},\"write_commit_ns\":{write_ns:?},\"read_verify_ns\":{read_ns:?},\"range_download_verify_ns\":{ranges_ns:?},\"ranges_per_download\":{}}}",
            value.len(), value.len().div_ceil(8192)
        ));
    }
    assert_eq!(store.usage.bytes, (128 + 2 * MAX_RECORD_BYTES) as i64);
    store.close().unwrap();
    drop(store);
    let started = Instant::now();
    let mut store = fixture.open(&host);
    let reopen_ns = nanos(started);
    let copy_directory = fixture.directory.join("copy");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&copy_directory)
        .unwrap();
    let key = fixture.key();
    let started = Instant::now();
    let mut copy = store
        .begin_copy(&host, &copy_directory.join("records.db"), key, &|| false)
        .unwrap()
        .commit(&host)
        .unwrap();
    let copy_commit_ns = nanos(started);
    assert!(copy.usage == store.usage);
    for (id, value) in &cases {
        let record = copy
            .begin_read(&host, id)
            .unwrap()
            .finish(&host)
            .unwrap()
            .unwrap();
        assert_eq!(record.revision, ITERATIONS as u64);
        assert!(
            record.value.as_slice() == value.as_slice(),
            "cost_copy_mismatch"
        );
    }
    copy.close().unwrap();
    drop(copy);
    store.close().unwrap();
    drop(store);
    println!(
        "sqlcipher_compression_cost {{\"strategy\":\"{strategy}\",\"iterations_per_case\":{ITERATIONS},\"records\":[{}],\"reopen_ns\":{reopen_ns},\"copy_commit_ns\":{copy_commit_ns},\"build\":\"{}\"}}",
        records.join(","),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
}
