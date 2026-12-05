//! Fixed-revision binary pulls use the real admitted worker and private WSS receipts.
//! This fixture seeds records directly so these journeys isolate range behavior.

use super::*;
use ekdys_storage::Compression;
use ring::digest::{Context as DigestContext, SHA256};
use std::time::Instant;

const PIECE_BYTES: usize = 8_192;
const BINARY_MARKER: &[u8] = b"synthetic binary record for authenticated WSS ranges";

pub(super) fn binary_record() -> Zeroizing<Vec<u8>> {
    let mut value = Zeroizing::new(vec![0; ekdys_storage::MAX_RECORD_BYTES]);
    for (counter, bytes) in value.chunks_mut(32).enumerate() {
        let mut hash = DigestContext::new(&SHA256);
        hash.update(b"Ekdys synthetic WSS binary record\0");
        hash.update(&u64::try_from(counter).unwrap().to_be_bytes());
        bytes.copy_from_slice(&hash.finish().as_ref()[..bytes.len()]);
    }
    value[..BINARY_MARKER.len()].copy_from_slice(BINARY_MARKER);
    assert!(std::str::from_utf8(&value).is_err());
    value
}

pub(super) fn seeded_server(
    records: &EncryptedRecords,
    alice: &[u8],
    bob: Option<&[u8]>,
    compression: Compression,
) -> DataServer {
    let mut initial = engine(StartupAuthorization::Approved);
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        initial.approve_application(capability).unwrap();
    }
    initial
        .create_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    assert_eq!(
        initial.write_storage("subject:1", None, alice, compression),
        Ok(1)
    );
    if let Some(bob) = bob {
        assert_eq!(
            initial.write_storage("subject:2", None, bob, compression),
            Ok(1)
        );
    }
    DataServer::new(initial)
}

fn range(expected: Option<&str>, offset: usize, length: usize) -> Value {
    json!({"operation":"read_range","expected":expected,"offset":offset,"length":length})
}

fn decode_value(value: &str) -> Zeroizing<Vec<u8>> {
    assert!(value.len() <= 10_924);
    let bytes = Zeroizing::new(data_encoding::BASE64.decode(value.as_bytes()).unwrap());
    assert!(bytes.len() <= PIECE_BYTES);
    assert_eq!(data_encoding::BASE64.encode(&bytes), value);
    bytes
}

fn expect_piece(
    client: &mut DataClient,
    expected: Option<&str>,
    offset: usize,
    length: usize,
    revision: &str,
    whole: &[u8],
) -> Zeroizing<Vec<u8>> {
    read_piece(client, expected, offset, length, revision, whole).0
}

fn read_piece(
    client: &mut DataClient,
    expected: Option<&str>,
    offset: usize,
    length: usize,
    revision: &str,
    whole: &[u8],
) -> (Zeroizing<Vec<u8>>, usize, u64) {
    let started = Instant::now();
    let (result, receipt_bytes) = client.request_with_size(range(expected, offset, length));
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap();
    let encoded = result["value"].as_str().unwrap();
    assert_eq!(
        result,
        json!({"version":1,"kind":"data_result","id":client.id,"status":"range",
            "operation":"read_range","revision":revision,"totalBytes":whole.len(),
            "offset":offset,"value":encoded})
    );
    let bytes = decode_value(encoded);
    assert_eq!(
        bytes.as_slice(),
        &whole[offset..whole.len().min(offset + length)]
    );
    (bytes, receipt_bytes, elapsed_us)
}

pub(super) fn pull_record(
    client: &mut DataClient,
    whole: &[u8],
    revision: &str,
    case: Option<&str>,
) {
    let mut restored = Zeroizing::new(Vec::with_capacity(whole.len()));
    let mut piece_us = Vec::new();
    let mut receipt_bytes = 0;
    let started = Instant::now();
    for offset in (0..whole.len()).step_by(PIECE_BYTES) {
        let expected = (offset != 0).then_some(revision);
        let (piece, bytes, elapsed_us) =
            read_piece(client, expected, offset, PIECE_BYTES, revision, whole);
        receipt_bytes += bytes;
        piece_us.push(elapsed_us);
        restored.extend_from_slice(&piece);
    }
    let total_us = u64::try_from(started.elapsed().as_micros()).unwrap();
    assert_eq!(restored.as_slice(), whole);
    if let Some(case) = case {
        assert_eq!(whole.len(), ekdys_storage::MAX_RECORD_BYTES);
        assert_eq!(piece_us.len(), 8);
        println!(
            "range_read_observation {}",
            json!({"case":case,"pieces":piece_us.len(),"plaintext_bytes":whole.len(),
                "receipt_bytes":receipt_bytes,"total_us":total_us,"piece_us":piece_us})
        );
    }
    // An explicit end offset is a present empty range, not a missing record.
    assert!(expect_piece(client, Some(revision), whole.len(), 1, revision, whole).is_empty());
}

pub(super) fn assert_tls(client: &DataClient) {
    assert_eq!(
        client.socket.get_ref().conn.protocol_version(),
        Some(rustls::ProtocolVersion::TLSv1_3)
    );
}

pub(super) fn assert_ciphertext(records: &EncryptedRecords) {
    records.assert_encrypted();
    for entry in fs::read_dir(&records.directory).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(
            !bytes
                .windows(BINARY_MARKER.len())
                .any(|part| part == BINARY_MARKER),
            "wss_range_plaintext_persisted"
        );
    }
}

#[test]
fn authenticated_wss_binary_ranges_are_private_and_reject_mixed_record_revisions() {
    let records = EncryptedRecords::new();
    let original = binary_record();
    let server = seeded_server(&records, &original, None, Compression::Disabled);
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    assert_tls(&alice);
    assert_tls(&bob);
    let revision = alice.snapshot["revision"].clone();
    let input_revision = alice.snapshot["inputRevision"].clone();
    assert_eq!(alice.snapshot, bob.snapshot);

    // A single outstanding pull provides backpressure without filling the
    // original eight-message outbound queue with an entire transfer.
    pull_record(&mut alice, &original, "1", Some("binary"));
    let missing = bob.request(range(None, 0, PIECE_BYTES));
    assert_eq!(
        missing,
        json!({"version":1,"kind":"data_result","id":bob.id,"status":"range",
            "operation":"read_range","revision":null,"totalBytes":null,"offset":0,"value":null})
    );
    bob.expect_write(None, "", "1");
    assert!(expect_piece(&mut bob, None, 0, PIECE_BYTES, "1", b"").is_empty());
    bob.expect_write(Some("1"), BOB_VALUE, "2");
    expect_piece(&mut bob, None, 0, PIECE_BYTES, "2", BOB_VALUE.as_bytes());

    let first = expect_piece(&mut alice, None, 0, PIECE_BYTES, "1", &original);
    assert_eq!(first.len(), PIECE_BYTES);
    alice.expect_write(Some("1"), ALICE_UPDATED, "2");
    alice.expect_rejected(
        range(Some("1"), PIECE_BYTES, PIECE_BYTES),
        "storage_revision_conflict",
    );
    // The caller discards the incomplete old aggregate and explicitly begins
    // again; no cursor or background snapshot can resurrect its old revision.
    drop(first);
    pull_record(&mut alice, ALICE_UPDATED.as_bytes(), "2", None);
    expect_piece(
        &mut bob,
        Some("2"),
        0,
        PIECE_BYTES,
        "2",
        BOB_VALUE.as_bytes(),
    );
    let metrics = server.metrics();
    assert_eq!(metrics["accepted"], 0);
    assert_eq!(metrics["extension_committed"], 0);
    assert_eq!(metrics["pipeline"]["fanout"]["count"], 0);
    let floor = alice.id;
    alice.close();
    bob.close();
    let mut reconnected = DataClient::new(&server, 1);
    assert_eq!(reconnected.id, floor);
    assert_eq!(reconnected.snapshot["revision"], revision);
    assert_eq!(reconnected.snapshot["inputRevision"], input_revision);
    expect_piece(
        &mut reconnected,
        Some("2"),
        0,
        PIECE_BYTES,
        "2",
        ALICE_UPDATED.as_bytes(),
    );
    reconnected.close();
    server.finish();
    assert_ciphertext(&records);
}

fn unavailable(client: &mut DataClient, code: &str) {
    assert_eq!(
        DataClient::read(&mut client.socket),
        json!({"version":1,"kind":"unavailable","code":code})
    );
}

fn restored_snapshot(client: &mut DataClient) {
    let snapshot = DataClient::read(&mut client.socket);
    assert_eq!(snapshot["kind"], "snapshot");
    assert_eq!(snapshot["view"]["input"]["id"], "record");
    assert_eq!(snapshot["requestFloor"], client.id);
    client.snapshot = snapshot;
}

#[test]
fn authenticated_wss_range_pulls_require_new_approval_after_revocation_and_lock() {
    let records = EncryptedRecords::new();
    let original = binary_record();
    let repeated = Zeroizing::new(vec![b'x'; ekdys_storage::MAX_RECORD_BYTES]);
    let server = seeded_server(&records, &original, Some(&repeated), Compression::IfSmaller);
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    assert_tls(&alice);
    assert_tls(&bob);
    expect_piece(&mut alice, None, 0, PIECE_BYTES, "1", &original);
    assert_eq!(
        server.action(ControlAction::RevokeApplication(Capability::StorageRead)),
        "control_ok"
    );
    alice.expect_rejected(
        range(Some("1"), PIECE_BYTES, PIECE_BYTES),
        "permission_denied",
    );
    bob.expect_rejected(range(None, 0, PIECE_BYTES), "permission_denied");
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageRead)),
        "control_ok"
    );
    expect_piece(
        &mut alice,
        Some("1"),
        PIECE_BYTES,
        PIECE_BYTES,
        "1",
        &original,
    );
    expect_piece(&mut bob, None, 0, PIECE_BYTES, "1", &repeated);

    assert_eq!(server.command("lock authorization"), "control_ok");
    unavailable(&mut alice, "authorization_locked");
    unavailable(&mut bob, "authorization_locked");
    alice.expect_rejected(
        range(Some("1"), 2 * PIECE_BYTES, PIECE_BYTES),
        "authorization_locked",
    );
    assert_eq!(server.command("unlock authorization"), "control_ok");
    unavailable(&mut alice, "plugin_disabled");
    unavailable(&mut bob, "plugin_disabled");
    assert_eq!(
        server.action(ControlAction::UnlockStorage(records.key())),
        "control_ok"
    );
    assert_eq!(
        server.command("start app"),
        "control_rejected permission_denied"
    );
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    unavailable(&mut alice, "plugin_disabled");
    unavailable(&mut bob, "plugin_disabled");
    assert_eq!(server.command("start app"), "control_ok");
    restored_snapshot(&mut alice);
    restored_snapshot(&mut bob);
    alice.expect_rejected(
        range(Some("1"), 2 * PIECE_BYTES, PIECE_BYTES),
        "permission_denied",
    );
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageRead)),
        "control_ok"
    );
    pull_record(&mut alice, &original, "1", None);
    pull_record(&mut bob, &repeated, "1", Some("repeated_text"));
    assert_eq!(server.metrics()["accepted"], 0);
    assert_eq!(server.metrics()["extension_committed"], 0);
    alice.close();
    bob.close();
    server.finish();
    assert_ciphertext(&records);
}

#[test]
fn authenticated_wss_trusted_compression_preserves_logical_ranges_across_new_owners() {
    let records = EncryptedRecords::new();
    let marker = b"synthetic independent compressed WSS document ";
    let mut repeated =
        Zeroizing::new(marker.repeat(ekdys_storage::MAX_RECORD_BYTES.div_ceil(marker.len())));
    repeated.truncate(ekdys_storage::MAX_RECORD_BYTES);
    let binary = binary_record();
    // Only this trusted fixture chooses the compression policy. Neither the
    // public request nor the admitted JS result can select it. Both records
    // contain independent synthetic bodies and no credentials or mixed secret.
    let server = seeded_server(&records, &repeated, Some(&binary), Compression::IfSmaller);
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    assert_tls(&alice);
    assert_tls(&bob);
    pull_record(
        &mut alice,
        &repeated,
        "1",
        Some("trusted_if_smaller_repeated"),
    );
    pull_record(&mut bob, &binary, "1", Some("trusted_if_smaller_binary"));
    // Client format/strategy claims remain unknown fields in the original
    // strict data envelope and cannot turn a read into a policy change.
    alice.id += 1;
    alice
        .socket
        .send(Message::Text(
            json!({"version":1,"kind":"data","id":alice.id,
        "revision":alice.snapshot["revision"],"inputRevision":alice.snapshot["inputRevision"],
        "action":"record","value":json!({"operation":"read"}).to_string(),
        "compression":"if_smaller"})
            .to_string()
            .into(),
        ))
        .unwrap();
    assert_eq!(
        DataClient::read(&mut alice.socket),
        json!({"version":1,"kind":"result",
        "id":alice.id,"status":"rejected","code":"invalid_input",
        "revision":alice.snapshot["revision"]})
    );
    let snapshot = DataClient::read(&mut alice.socket);
    assert_eq!(snapshot["kind"], "snapshot");
    assert_eq!(snapshot["revision"], alice.snapshot["revision"]);
    assert_eq!(snapshot["inputRevision"], alice.snapshot["inputRevision"]);
    assert_eq!(snapshot["requestFloor"], alice.id - 1);
    alice.snapshot = snapshot;
    expect_piece(&mut alice, Some("1"), 8_192, PIECE_BYTES, "1", &repeated);
    let metrics = server.metrics();
    assert_eq!(metrics["accepted"], 0);
    assert_eq!(metrics["extension_committed"], 0);
    assert_eq!(metrics["pipeline"]["fanout"]["count"], 0);
    alice.close();
    bob.close();
    server.finish();
    assert_ciphertext(&records);
    for entry in fs::read_dir(&records.directory).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.windows(marker.len()).any(|part| part == marker));
    }

    // A fresh Engine owns neither the former Host's grants nor any in-memory
    // compression policy. Persisted authenticated metadata determines decoding.
    let mut reopened = engine(StartupAuthorization::AwaitingConsent);
    reopened
        .open_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    let server = DataServer::new(reopened);
    assert_eq!(
        server.command("start app"),
        "control_rejected permission_denied"
    );
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    assert_eq!(server.command("start app"), "control_ok");
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    alice.expect_rejected(range(None, 0, PIECE_BYTES), "permission_denied");
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageRead)),
        "control_ok"
    );
    pull_record(&mut alice, &repeated, "1", None);
    pull_record(&mut bob, &binary, "1", None);
    alice.expect_rejected(
        json!({"operation":"write","expected":"1","value":ALICE_UPDATED}),
        "permission_denied",
    );
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );
    // Public writes explicitly stay uncompressed. Replacing a compressed row
    // with small and then empty bodies preserves CAS and missing/empty meaning.
    alice.expect_write(Some("1"), ALICE_UPDATED, "2");
    alice.expect_read(Some("2"), Some(ALICE_UPDATED));
    pull_record(&mut alice, ALICE_UPDATED.as_bytes(), "2", None);
    alice.expect_write(Some("2"), "", "3");
    alice.expect_read(Some("3"), Some(""));
    assert!(expect_piece(&mut alice, Some("3"), 0, PIECE_BYTES, "3", b"").is_empty());
    expect_piece(&mut bob, Some("1"), 16_384, PIECE_BYTES, "1", &binary);
    alice.close();
    bob.close();
    server.finish();
    assert_ciphertext(&records);
}
