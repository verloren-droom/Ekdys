//! Public bounded uploads use original WSS sessions, the admitted selector,
//! real workers and a single SQLCipher CAS; chunks never enter the selector.

use super::range_tests::{
    assert_ciphertext, assert_tls, binary_record, pull_record, seeded_server,
};
use super::*;

const CHUNK_BYTES: usize = 4_096;

impl DataClient {
    fn upload(&mut self, envelope: Value) -> Value {
        self.upload_with_size(envelope).0
    }

    fn upload_with_size(&mut self, mut envelope: Value) -> (Value, usize, usize) {
        self.id += 1;
        let fields = envelope.as_object_mut().unwrap();
        fields.insert("version".into(), json!(1));
        fields.insert("kind".into(), json!("upload"));
        fields.insert("id".into(), json!(self.id));
        let text = Zeroizing::new(envelope.to_string());
        assert!(text.len() <= 16_384);
        let request_bytes = text.len();
        self.socket
            .send(Message::Text(text.as_str().into()))
            .unwrap();
        let receipt = self.socket.read().unwrap().into_text().unwrap();
        let receipt_bytes = receipt.len();
        let result = parse_json(&receipt).unwrap();
        assert_eq!(result["version"], 1);
        assert_eq!(result["kind"], "upload_result");
        assert_eq!(result["id"], self.id);
        (result, request_bytes, receipt_bytes)
    }

    fn begin_upload(&mut self, expected: Option<&str>, total_bytes: usize) -> u64 {
        let envelope = self.upload_begin_envelope(expected, total_bytes);
        let result = self.upload(envelope);
        let upload = self.id;
        staged(self, &result, upload, 0, total_bytes);
        upload
    }

    fn upload_begin_envelope(&self, expected: Option<&str>, total_bytes: usize) -> Value {
        json!({"operation":"begin", "revision":self.snapshot["revision"],
            "inputRevision":self.snapshot["inputRevision"], "action":"record",
            "value":json!({"operation":"write_upload","expected":expected,
                "totalBytes":total_bytes}).to_string()})
    }

    fn append_upload(&mut self, upload: u64, offset: usize, bytes: &[u8]) -> Value {
        self.upload(append(upload, offset, data_encoding::BASE64.encode(bytes)))
    }
}

fn append(upload: u64, offset: usize, encoded: String) -> Value {
    json!({"operation":"append","uploadId":upload,"offset":offset,"value":encoded})
}

fn staged(client: &DataClient, result: &Value, upload: u64, offset: usize, total_bytes: usize) {
    assert_eq!(
        *result,
        json!({"version":1,"kind":"upload_result","id":client.id,"uploadId":upload,
            "status":"staged","code":"upload_staged","nextOffset":offset,
            "totalBytes":total_bytes})
    );
}

fn committed(client: &DataClient, result: &Value, upload: u64, revision: &str) {
    assert_eq!(
        *result,
        json!({"version":1,"kind":"upload_result","id":client.id,"uploadId":upload,
            "status":"committed","code":"storage_committed","recordRevision":revision})
    );
}

fn rejected(client: &DataClient, result: &Value, upload: u64, code: &str) {
    assert_eq!(
        *result,
        json!({"version":1,"kind":"upload_result","id":client.id,"uploadId":upload,
            "status":"rejected","code":code})
    );
}

fn assert_no_publication(server: &DataServer) {
    let metrics = server.metrics();
    assert_eq!(metrics["accepted"], 0);
    assert_eq!(metrics["extension_committed"], 0);
    assert_eq!(metrics["pipeline"]["fanout"]["count"], 0);
}

#[test]
fn authenticated_wss_full_binary_upload_commits_once_then_fixed_ranges_restore_exact_bytes() {
    let records = EncryptedRecords::new();
    let binary = binary_record();
    let server = seeded_server(
        &records,
        ALICE_ORIGINAL.as_bytes(),
        None,
        ekdys_storage::Compression::Disabled,
    );
    let mut alice = DataClient::new(&server, 1);
    assert_tls(&alice);
    let view_revision = alice.snapshot["revision"].clone();
    let input_revision = alice.snapshot["inputRevision"].clone();
    let started = Instant::now();
    let begin = alice.upload_begin_envelope(Some("1"), binary.len());
    let (result, mut request_bytes, mut receipt_bytes) = alice.upload_with_size(begin);
    let upload = alice.id;
    staged(&alice, &result, upload, 0, binary.len());
    let mut chunk_us = Vec::new();
    for (index, bytes) in binary.chunks(CHUNK_BYTES).enumerate() {
        // Even after fifteen acknowledged pieces no database update exists.
        if index == 15 {
            alice.expect_read(Some("1"), Some(ALICE_ORIGINAL));
        }
        let part_started = Instant::now();
        let (result, sent, received) = alice.upload_with_size(append(
            upload,
            index * CHUNK_BYTES,
            data_encoding::BASE64.encode(bytes),
        ));
        chunk_us.push(u64::try_from(part_started.elapsed().as_micros()).unwrap());
        request_bytes += sent;
        receipt_bytes += received;
        if index == 15 {
            committed(&alice, &result, upload, "2");
        } else {
            staged(
                &alice,
                &result,
                upload,
                (index + 1) * CHUNK_BYTES,
                binary.len(),
            );
        }
    }
    let total_us = u64::try_from(started.elapsed().as_micros()).unwrap();
    assert_eq!(chunk_us.len(), 16);
    pull_record(&mut alice, &binary, "2", None);
    println!(
        "record_upload_observation {}",
        json!({"case":"binary_64k",
        "chunks":chunk_us.len(),"plaintext_bytes":binary.len(),"request_bytes":request_bytes,
        "receipt_bytes":receipt_bytes,"total_us":total_us,"chunk_us":chunk_us})
    );
    assert_no_publication(&server);
    let request_floor = alice.id;
    alice.close();
    let mut reconnected = DataClient::new(&server, 1);
    assert_eq!(reconnected.id, request_floor);
    assert_eq!(reconnected.snapshot["revision"], view_revision);
    assert_eq!(reconnected.snapshot["inputRevision"], input_revision);
    // Repeating the terminal piece cannot create a second committed revision.
    let result = reconnected.append_upload(upload, 15 * CHUNK_BYTES, &binary[15 * CHUNK_BYTES..]);
    rejected(&reconnected, &result, upload, "upload_missing");
    pull_record(&mut reconnected, &binary, "2", None);
    reconnected.close();
    server.finish();
    assert_ciphertext(&records);
}

#[test]
fn authenticated_wss_uploads_keep_two_subjects_and_empty_records_independent() {
    let records = EncryptedRecords::new();
    let server = seeded_server(
        &records,
        ALICE_ORIGINAL.as_bytes(),
        Some(BOB_VALUE.as_bytes()),
        ekdys_storage::Compression::Disabled,
    );
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    bob.expect_read(Some("1"), Some(BOB_VALUE));
    let alice_upload = alice.begin_upload(Some("1"), 3);
    let bob_upload = bob.begin_upload(Some("1"), 0);
    assert_ne!(alice_upload, bob_upload);
    let result = bob.append_upload(alice_upload, 0, &[0, 255, 17]);
    rejected(&bob, &result, alice_upload, "upload_missing");
    // A wrong association discards only Bob's candidate. Alice's original
    // candidate still completes, and Bob can explicitly begin again.
    let bob_upload = bob.begin_upload(Some("1"), 0);
    alice.expect_read(Some("1"), Some(ALICE_ORIGINAL));
    bob.expect_read(Some("1"), Some(BOB_VALUE));
    let result = alice.append_upload(alice_upload, 0, &[0, 255, 17]);
    committed(&alice, &result, alice_upload, "2");
    let result = bob.append_upload(bob_upload, 0, b"");
    committed(&bob, &result, bob_upload, "2");
    bob.expect_read(Some("2"), Some(""));
    pull_record(&mut alice, &[0, 255, 17], "2", None);
    // A caller supplied record name is rejected by the admitted selector.
    let mut begin = bob.upload_begin_envelope(Some("2"), 1);
    begin["value"] = json!(
        json!({"operation":"write_upload","expected":"2",
        "totalBytes":1,"record":"subject:1"})
        .to_string()
    );
    let result = bob.upload(begin);
    rejected(&bob, &result, bob.id, "script_execution");
    bob.expect_read(Some("2"), Some(""));
    assert_no_publication(&server);
    alice.close();
    bob.close();
    server.finish();
    assert_ciphertext(&records);
}

#[test]
fn authenticated_wss_upload_final_cas_preserves_a_concurrent_committed_update() {
    let records = EncryptedRecords::new();
    let server = seeded_server(
        &records,
        ALICE_ORIGINAL.as_bytes(),
        None,
        ekdys_storage::Compression::Disabled,
    );
    let mut alice = DataClient::new(&server, 1);
    let upload = alice.begin_upload(Some("1"), CHUNK_BYTES + 1);
    let result = alice.append_upload(upload, 0, &vec![42; CHUNK_BYTES]);
    staged(&alice, &result, upload, CHUNK_BYTES, CHUNK_BYTES + 1);
    alice.expect_write(Some("1"), ALICE_UPDATED, "2");
    let result = alice.append_upload(upload, CHUNK_BYTES, &[99]);
    rejected(&alice, &result, upload, "storage_revision_conflict");
    alice.expect_read(Some("2"), Some(ALICE_UPDATED));
    let fresh = alice.begin_upload(Some("2"), ALICE_RECOVERED.len());
    let result = alice.append_upload(fresh, 0, ALICE_RECOVERED.as_bytes());
    committed(&alice, &result, fresh, "3");
    alice.expect_read(Some("3"), Some(ALICE_RECOVERED));
    alice.close();
    server.finish();
    assert_ciphertext(&records);
}

#[test]
fn authenticated_wss_uploads_cannot_resume_after_close_or_reapproval() {
    let records = EncryptedRecords::new();
    let server = seeded_server(
        &records,
        ALICE_ORIGINAL.as_bytes(),
        None,
        ekdys_storage::Compression::Disabled,
    );
    let mut alice = DataClient::new(&server, 1);
    let disconnected = alice.begin_upload(Some("1"), CHUNK_BYTES + 1);
    let result = alice.append_upload(disconnected, 0, &vec![71; CHUNK_BYTES]);
    staged(&alice, &result, disconnected, CHUNK_BYTES, CHUNK_BYTES + 1);
    let floor = alice.id;
    alice.close();
    let mut alice = DataClient::new(&server, 1);
    assert_eq!(alice.id, floor);
    let result = alice.append_upload(disconnected, CHUNK_BYTES, &[72]);
    rejected(&alice, &result, disconnected, "upload_missing");
    alice.expect_read(Some("1"), Some(ALICE_ORIGINAL));
    let revoked = alice.begin_upload(Some("1"), 1);
    assert_eq!(
        server.action(ControlAction::RevokeApplication(Capability::StorageWrite)),
        "control_ok"
    );
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );
    let result = alice.append_upload(revoked, 0, &[73]);
    rejected(&alice, &result, revoked, "upload_missing");
    alice.expect_read(Some("1"), Some(ALICE_ORIGINAL));
    let fresh = alice.begin_upload(Some("1"), ALICE_RECOVERED.len());
    let result = alice.append_upload(fresh, 0, ALICE_RECOVERED.as_bytes());
    committed(&alice, &result, fresh, "2");
    alice.expect_read(Some("2"), Some(ALICE_RECOVERED));
    alice.close();
    server.finish();
    assert_ciphertext(&records);
}

#[test]
fn authenticated_wss_malformed_uploads_drop_candidates_without_partial_writes() {
    let records = EncryptedRecords::new();
    let server = seeded_server(
        &records,
        ALICE_ORIGINAL.as_bytes(),
        None,
        ekdys_storage::Compression::Disabled,
    );
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    // Wrong ordering, short/empty/oversized intermediate pieces, nonzero pad
    // bits and missing padding all fail before CAS. Each failure releases its
    // slot, keeping the complete journey inside the original 32 messages/s.
    for (total, offset, encoded) in [
        (
            CHUNK_BYTES + 1,
            1,
            data_encoding::BASE64.encode(&vec![4; CHUNK_BYTES]),
        ),
        (CHUNK_BYTES + 1, 0, data_encoding::BASE64.encode(&[4])),
        (1, 0, "AB==".to_owned()),
        (CHUNK_BYTES + 1, 0, String::new()),
        (
            CHUNK_BYTES + 1,
            0,
            data_encoding::BASE64.encode(&vec![4; CHUNK_BYTES + 1]),
        ),
        (1, 0, "AA".to_owned()),
    ] {
        let upload = alice.begin_upload(Some("1"), total);
        let result = alice.upload(append(upload, offset, encoded));
        rejected(&alice, &result, upload, "invalid_upload_chunk");
        alice.expect_read(Some("1"), Some(ALICE_ORIGINAL));
    }
    let duplicate = alice.begin_upload(Some("1"), CHUNK_BYTES + 1);
    let first = vec![5; CHUNK_BYTES];
    let result = alice.append_upload(duplicate, 0, &first);
    staged(&alice, &result, duplicate, CHUNK_BYTES, CHUNK_BYTES + 1);
    let result = alice.append_upload(duplicate, 0, &first);
    rejected(&alice, &result, duplicate, "invalid_upload_chunk");
    let result = alice.append_upload(duplicate, CHUNK_BYTES, &[6]);
    rejected(&alice, &result, duplicate, "upload_missing");
    alice.expect_read(Some("1"), Some(ALICE_ORIGINAL));
    let oversized = bob.upload_begin_envelope(None, ekdys_storage::MAX_RECORD_BYTES + 1);
    let result = bob.upload(oversized);
    rejected(&bob, &result, bob.id, "script_execution");
    bob.expect_read(None, None);
    let cancelled = bob.begin_upload(None, 1);
    let result = bob.upload(json!({"operation":"cancel","uploadId":cancelled}));
    assert_eq!(
        result,
        json!({"version":1,"kind":"upload_result","id":bob.id,
        "uploadId":cancelled,"status":"cancelled","code":"upload_cancelled"})
    );
    let result = bob.upload(json!({"operation":"cancel","uploadId":cancelled}));
    rejected(&bob, &result, cancelled, "upload_missing");
    bob.expect_read(None, None);
    let fresh = alice.begin_upload(Some("1"), ALICE_UPDATED.len());
    let result = alice.append_upload(fresh, 0, ALICE_UPDATED.as_bytes());
    committed(&alice, &result, fresh, "2");
    alice.expect_read(Some("2"), Some(ALICE_UPDATED));
    assert_no_publication(&server);
    alice.close();
    bob.close();
    server.finish();
    assert_ciphertext(&records);
}

#[test]
fn authenticated_wss_idle_upload_expires_and_explicit_read_reconciles_a_discarded_receipt() {
    let records = EncryptedRecords::new();
    let server = seeded_server(
        &records,
        ALICE_ORIGINAL.as_bytes(),
        None,
        ekdys_storage::Compression::Disabled,
    );
    let mut alice = DataClient::new(&server, 1);
    let expired = alice.begin_upload(Some("1"), 1);
    // This is the actual original one-second parent budget, not a relaxed test
    // policy or a fresh deadline for each appended message.
    thread::sleep(Duration::from_millis(1_100));
    let result = alice.append_upload(expired, 0, &[8]);
    // An idle sweep may already have removed the candidate. If the append
    // observes it first, the unchanged parent deadline rejects and removes it.
    let code = match result["code"].as_str() {
        Some("upload_missing") => "upload_missing",
        Some("request_expired") => "request_expired",
        _ => panic!("unexpected expired-upload receipt: {result}"),
    };
    rejected(&alice, &result, expired, code);
    let removed = alice.append_upload(expired, 0, &[8]);
    rejected(&alice, &removed, expired, "upload_missing");
    alice.expect_read(Some("1"), Some(ALICE_ORIGINAL));
    let upload = alice.begin_upload(Some("1"), ALICE_UPDATED.len());
    alice.id += 1;
    let mut envelope = append(
        upload,
        0,
        data_encoding::BASE64.encode(ALICE_UPDATED.as_bytes()),
    );
    let fields = envelope.as_object_mut().unwrap();
    fields.insert("version".into(), json!(1));
    fields.insert("kind".into(), json!("upload"));
    fields.insert("id".into(), json!(alice.id));
    alice
        .socket
        .send(Message::Text(envelope.to_string().into()))
        .unwrap();
    // Deliberately discard the receipt at the application boundary. This does
    // not claim transport packet loss or a simulated SQLite unknown COMMIT.
    let discarded = alice.socket.read().unwrap().into_text().unwrap();
    drop(discarded);
    let floor = alice.id;
    alice.close();
    let mut reconnected = DataClient::new(&server, 1);
    assert_eq!(reconnected.id, floor);
    reconnected.expect_read(Some("2"), Some(ALICE_UPDATED));
    let result = reconnected.append_upload(upload, 0, ALICE_UPDATED.as_bytes());
    rejected(&reconnected, &result, upload, "upload_missing");
    // Retrying with the old expected revision is an explicit conflict, not a
    // second write hidden behind an optimistic retransmission.
    let retry = reconnected.begin_upload(Some("1"), ALICE_RECOVERED.len());
    let result = reconnected.append_upload(retry, 0, ALICE_RECOVERED.as_bytes());
    rejected(&reconnected, &result, retry, "storage_revision_conflict");
    reconnected.expect_read(Some("2"), Some(ALICE_UPDATED));
    reconnected.close();
    server.finish();
    assert_ciphertext(&records);
}
