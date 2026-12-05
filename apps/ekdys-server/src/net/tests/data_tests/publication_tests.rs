//! Event-log receipts over real local TLS/WSS, the admitted worker and SQLCipher.
//! Dropping an already-read receipt models caller uncertainty, not packet loss.

use super::*;

const FIRST_KEY: &str = "00000000000000000000000000000001";
const SECOND_KEY: &str = "00000000000000000000000000000002";
const THIRD_KEY: &str = "00000000000000000000000000000003";
const FOURTH_KEY: &str = "00000000000000000000000000000004";
const ALICE_EVENT: &str = "synthetic Alice immutable publication";
const BOB_EVENT: &str = "synthetic Bob independent publication";
const SECOND_EVENT: &str = "synthetic Alice publication after renewed write approval";
const THIRD_EVENT: &str = "synthetic Alice final event within the shared quota";
const REJECTED_EVENT: &str = "synthetic publication beyond the shared quota";

fn event_value(text: &str) -> String {
    json!({"topic":"notice","payload":{"text":text}}).to_string()
}

fn request(client: &mut DataClient, mut message: Value) -> Value {
    client.id += 1;
    message["id"] = Value::from(client.id);
    client
        .socket
        .send(Message::Text(message.to_string().into()))
        .unwrap();
    let result = DataClient::read(&mut client.socket);
    assert_eq!(result["version"], 1);
    assert_eq!(result["kind"], "event_result");
    assert_eq!(result["id"], client.id);
    assert_eq!(result["key"], message["key"]);
    result
}

fn publish_at(
    client: &mut DataClient,
    key: &str,
    action: &str,
    value: &str,
    revisions: (u64, u64),
) -> Value {
    request(
        client,
        json!({"version":1,"kind":"event","operation":"publish","key":key,
            "revision":revisions.0,"inputRevision":revisions.1,"action":action,"value":value}),
    )
}

fn publish(client: &mut DataClient, key: &str, value: &str) -> Value {
    let revisions = (
        client.snapshot["revision"].as_u64().unwrap(),
        client.snapshot["inputRevision"].as_u64().unwrap(),
    );
    publish_at(client, key, "record", value, revisions)
}

fn lookup(client: &mut DataClient, key: &str) -> Value {
    request(
        client,
        json!({"version":1,"kind":"event","operation":"lookup","key":key}),
    )
}

fn committed(id: u64, key: &str, duplicate: bool) -> Value {
    json!({"version":1,"kind":"event_result","id":id,"key":key,
        "status":"committed","duplicate":duplicate})
}

fn rejected(id: u64, key: &str, code: &str) -> Value {
    json!({"version":1,"kind":"event_result","id":id,"key":key,
        "status":"rejected","code":code})
}

fn expect_found(client: &mut DataClient, key: &str, text: &str) {
    let result = lookup(client, key);
    assert_eq!(
        result,
        json!({"version":1,"kind":"event_result","id":client.id,"key":key,
            "status":"found","topic":"notice","payload":{"text":text}})
    );
}

fn expect_missing(client: &mut DataClient, key: &str) {
    let result = lookup(client, key);
    assert_eq!(
        result,
        json!({"version":1,"kind":"event_result","id":client.id,"key":key,"status":"missing"})
    );
}

fn assert_no_application_commit(server: &DataServer, fanout_count: u64) {
    let metrics = server.metrics();
    assert_eq!(metrics["accepted"], 0);
    assert_eq!(metrics["extension_committed"], 0);
    assert_eq!(metrics["pipeline"]["fanout"]["count"], fanout_count);
}

fn assert_event_ciphertext(records: &EncryptedRecords) {
    records.assert_encrypted();
    for entry in fs::read_dir(&records.directory).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        for plaintext in [
            ALICE_EVENT,
            BOB_EVENT,
            SECOND_EVENT,
            THIRD_EVENT,
            REJECTED_EVENT,
        ] {
            assert!(
                !bytes
                    .windows(plaintext.len())
                    .any(|window| window == plaintext.as_bytes()),
                "wss_publication_plaintext_persisted"
            );
        }
    }
}

#[test]
fn authenticated_wss_publications_reconcile_without_reexecution_and_survive_a_fresh_owner() {
    let records = EncryptedRecords::new();
    let mut initial = engine(StartupAuthorization::Approved);
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        initial.approve_application(capability).unwrap();
    }
    initial
        .create_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    let revision = initial.revision();
    let input_revision = initial.input_revision();
    let server = DataServer::new(initial);
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    let original_view = alice.snapshot["view"].clone();
    assert_eq!(alice.snapshot, bob.snapshot);
    let alice_value = event_value(ALICE_EVENT);

    let first = publish(&mut alice, FIRST_KEY, &alice_value);
    assert_eq!(first, committed(alice.id, FIRST_KEY, false));
    // The actual socket delivered a complete committed receipt. Deliberately
    // discard that observation to exercise caller-led reconciliation; no real
    // network loss, partial server reply or crash is claimed by this test.
    drop(first);
    let executions = server.metrics()["application_execution"]["count"]
        .as_u64()
        .unwrap();
    expect_found(&mut alice, FIRST_KEY, ALICE_EVENT);
    let duplicate = publish_at(
        &mut alice,
        FIRST_KEY,
        "record",
        &alice_value,
        (revision + 1, input_revision + 1),
    );
    assert_eq!(duplicate, committed(alice.id, FIRST_KEY, true));
    let conflict = publish_at(
        &mut alice,
        FIRST_KEY,
        "other",
        &alice_value,
        (revision, input_revision),
    );
    assert_eq!(
        conflict,
        rejected(alice.id, FIRST_KEY, "publication_conflict")
    );
    let conflict = publish(
        &mut alice,
        FIRST_KEY,
        &event_value("changed original event"),
    );
    assert_eq!(
        conflict,
        rejected(alice.id, FIRST_KEY, "publication_conflict")
    );
    assert_eq!(
        server.metrics()["application_execution"]["count"],
        executions,
        "lookup, duplicate and same-key conflicts must not run the worker again"
    );
    expect_found(&mut alice, FIRST_KEY, ALICE_EVENT);

    // Bob's next exact response also detects an unwanted Alice broadcast or
    // private receipt on this already-connected peer socket.
    expect_missing(&mut bob, FIRST_KEY);
    let bob_value = event_value(BOB_EVENT);
    let committed_bob = publish(&mut bob, FIRST_KEY, &bob_value);
    assert_eq!(committed_bob, committed(bob.id, FIRST_KEY, false));
    expect_found(&mut bob, FIRST_KEY, BOB_EVENT);
    expect_found(&mut alice, FIRST_KEY, ALICE_EVENT);

    assert_eq!(
        server.action(ControlAction::RevokeApplication(Capability::StorageRead)),
        "control_ok"
    );
    let denied = lookup(&mut alice, FIRST_KEY);
    assert_eq!(denied, rejected(alice.id, FIRST_KEY, "permission_denied"));
    let denied = publish(&mut alice, FIRST_KEY, &alice_value);
    assert_eq!(denied, rejected(alice.id, FIRST_KEY, "permission_denied"));
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageRead)),
        "control_ok"
    );
    expect_found(&mut alice, FIRST_KEY, ALICE_EVENT);

    assert_eq!(
        server.action(ControlAction::RevokeApplication(Capability::StorageWrite)),
        "control_ok"
    );
    let second_value = event_value(SECOND_EVENT);
    let executions = server.metrics()["application_execution"]["count"].clone();
    let denied = publish(&mut alice, SECOND_KEY, &second_value);
    assert_eq!(denied, rejected(alice.id, SECOND_KEY, "permission_denied"));
    expect_missing(&mut alice, SECOND_KEY);
    let duplicate = publish(&mut alice, FIRST_KEY, &alice_value);
    assert_eq!(duplicate, committed(alice.id, FIRST_KEY, true));
    assert_eq!(
        server.metrics()["application_execution"]["count"],
        executions,
        "write refusal and duplicate confirmation must not start a worker"
    );
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );
    let second = publish(&mut alice, SECOND_KEY, &second_value);
    assert_eq!(second, committed(alice.id, SECOND_KEY, false));
    let third = publish(&mut alice, THIRD_KEY, &event_value(THIRD_EVENT));
    assert_eq!(third, committed(alice.id, THIRD_KEY, false));
    // The shared native fixture permits four total records. Alice owns three
    // immutable keys and Bob owns one, so a fifth event must preserve all four.
    let executions = server.metrics()["application_execution"]["count"].clone();
    let full = publish(&mut alice, FOURTH_KEY, &event_value(REJECTED_EVENT));
    assert_eq!(
        full,
        rejected(alice.id, FOURTH_KEY, "storage_quota_exceeded")
    );
    assert_eq!(
        server.metrics()["application_execution"]["count"],
        executions,
        "a full journal must not start a worker for a missing key"
    );
    expect_missing(&mut alice, FOURTH_KEY);
    expect_found(&mut alice, FIRST_KEY, ALICE_EVENT);
    expect_found(&mut alice, SECOND_KEY, SECOND_EVENT);
    expect_found(&mut alice, THIRD_KEY, THIRD_EVENT);
    expect_found(&mut bob, FIRST_KEY, BOB_EVENT);
    alice.expect_read(None, None);
    assert_no_application_commit(&server, 0);
    let floor = alice.id;
    bob.close();
    alice.close();
    let mut reconnected = DataClient::new(&server, 1);
    assert_eq!(reconnected.id, floor);
    assert_eq!(reconnected.snapshot["revision"], revision);
    assert_eq!(reconnected.snapshot["inputRevision"], input_revision);
    assert_eq!(reconnected.snapshot["view"], original_view);
    expect_found(&mut reconnected, FIRST_KEY, ALICE_EVENT);
    reconnected.close();
    server.finish();
    assert_event_ciphertext(&records);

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
    let fanout_count = server.metrics()["pipeline"]["fanout"]["count"]
        .as_u64()
        .unwrap();
    let mut alice = DataClient::new(&server, 1);
    assert_eq!(alice.snapshot["view"], original_view);
    let denied = lookup(&mut alice, FIRST_KEY);
    assert_eq!(denied, rejected(alice.id, FIRST_KEY, "permission_denied"));
    let denied = publish(&mut alice, FIRST_KEY, &alice_value);
    assert_eq!(denied, rejected(alice.id, FIRST_KEY, "permission_denied"));
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageRead)),
        "control_ok"
    );
    let executions = server.metrics()["application_execution"]["count"]
        .as_u64()
        .unwrap();
    expect_found(&mut alice, FIRST_KEY, ALICE_EVENT);
    let duplicate = publish_at(
        &mut alice,
        FIRST_KEY,
        "record",
        &alice_value,
        (revision + 1, input_revision + 1),
    );
    assert_eq!(duplicate, committed(alice.id, FIRST_KEY, true));
    assert_eq!(
        server.metrics()["application_execution"]["count"],
        executions
    );
    let denied = publish(&mut alice, FOURTH_KEY, &event_value(REJECTED_EVENT));
    assert_eq!(denied, rejected(alice.id, FOURTH_KEY, "permission_denied"));
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );
    let full = publish(&mut alice, FOURTH_KEY, &event_value(REJECTED_EVENT));
    assert_eq!(
        full,
        rejected(alice.id, FOURTH_KEY, "storage_quota_exceeded")
    );
    assert_eq!(
        server.metrics()["application_execution"]["count"],
        executions,
        "fresh owners must reject denied/full creation without worker execution"
    );
    expect_missing(&mut alice, FOURTH_KEY);
    expect_found(&mut alice, FIRST_KEY, ALICE_EVENT);
    expect_found(&mut alice, SECOND_KEY, SECOND_EVENT);
    expect_found(&mut alice, THIRD_KEY, THIRD_EVENT);
    let mut bob = DataClient::new(&server, 2);
    expect_found(&mut bob, FIRST_KEY, BOB_EVENT);
    assert_no_application_commit(&server, fanout_count);
    alice.close();
    bob.close();
    server.finish();
    assert_event_ciphertext(&records);
}
