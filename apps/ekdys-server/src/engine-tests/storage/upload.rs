//! Real encrypted commits after bounded, ordered public upload messages.

use super::*;
use crate::engine::{DispatchResult, REQUEST_TIMEOUT, RequestControl};

type Selector = dyn Fn(&Value) -> Result<String, ServerError> + Send + Sync;

fn selected(input: &Value) -> Result<String, ServerError> {
    let request = &input["request"];
    assert_eq!(request.as_object().unwrap().len(), 4);
    let command = parse_json(request["value"].as_str().unwrap()).unwrap();
    Ok(
        json!({"dataVersion":1,"operation":"write_upload","record":request["source"],
        "expected":command["expected"],"totalBytes":command["totalBytes"]})
        .to_string(),
    )
}

fn upload_engine(fixture: &Fixture, selector: Arc<Selector>) -> Engine {
    let app = storage_application();
    let policy = crate::test_support::authorization_policy(&app, None);
    let original = evaluator();
    let evaluate: Arc<Evaluation> = Arc::new(move |source, raw, cancellation, report| {
        let input = parse_json(raw).unwrap();
        if input["dataVersion"] == 1 {
            selector(&input)
        } else {
            original(source, raw, cancellation, report)
        }
    });
    let mut engine = Engine::new(
        app,
        None,
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
        policy,
        StartupAuthorization::Approved,
    )
    .unwrap();
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        engine.approve_application(capability).unwrap();
    }
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    engine
}

fn envelope(engine: &Engine, subject: &str, operation: &str) -> Value {
    json!({"version":1,"kind":"upload","operation":operation,
        "id":engine.request_floor(subject).unwrap()+1})
}

fn begin_request(engine: &Engine, subject: &str, size: usize, expected: Option<u64>) -> Value {
    let mut request = envelope(engine, subject, "begin");
    request["revision"] = json!(engine.revision());
    request["inputRevision"] = json!(engine.input_revision());
    request["action"] = json!("append");
    request["value"] = json!(
        json!({"totalBytes":size,"expected":expected.map(|value|value.to_string())}).to_string()
    );
    request
}

fn append_request(
    engine: &Engine,
    subject: &str,
    upload: u64,
    offset: usize,
    value: &[u8],
) -> Value {
    let mut request = envelope(engine, subject, "append");
    request["uploadId"] = json!(upload);
    request["offset"] = json!(offset);
    request["value"] = json!(data_encoding::BASE64.encode(value));
    request
}

fn dispatch_with(
    engine: &mut Engine,
    subject: &str,
    connection: u64,
    request: &Value,
    closed: &AtomicBool,
    deadline: Instant,
) -> Result<Value, &'static str> {
    let shutdown = AtomicBool::new(false);
    match engine.dispatch_connection(
        subject,
        connection,
        &request.to_string(),
        &RequestControl::new(
            closed,
            Instant::now() + Duration::from_secs(60),
            &shutdown,
            deadline,
        ),
    )? {
        DispatchResult::Upload(result) => Ok(serde_json::to_value(result).unwrap()),
        _ => panic!("upload crossed another request boundary"),
    }
}

fn dispatch(engine: &mut Engine, subject: &str, connection: u64, request: &Value) -> Value {
    dispatch_with(
        engine,
        subject,
        connection,
        request,
        &AtomicBool::new(false),
        Instant::now() + REQUEST_TIMEOUT,
    )
    .unwrap()
}

fn begin(
    engine: &mut Engine,
    subject: &str,
    connection: u64,
    size: usize,
    expected: Option<u64>,
) -> u64 {
    let request = begin_request(engine, subject, size, expected);
    let id = request["id"].as_u64().unwrap();
    let result = dispatch(engine, subject, connection, &request);
    assert_eq!(
        result,
        json!({"version":1,"kind":"upload_result","id":id,"uploadId":id,
        "status":"staged","code":"upload_staged","nextOffset":0,"totalBytes":size})
    );
    id
}

fn assert_record(engine: &mut Engine, subject: &str, expected_revision: u64, expected: &[u8]) {
    let record = engine.read_storage(subject).unwrap().unwrap();
    assert_eq!(record.revision, expected_revision);
    assert!(
        record.value.as_slice() == expected,
        "upload changed the wrong record bytes"
    );
}

#[test]
fn maximum_binary_upload_is_atomic_and_never_sends_its_body_to_the_worker() {
    let fixture = Fixture::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let mut engine = upload_engine(
        &fixture,
        Arc::new(move |input| {
            counted.fetch_add(1, Ordering::SeqCst);
            assert!(input["request"]["value"].as_str().unwrap().len() < 64);
            selected(input)
        }),
    );
    assert_eq!(
        engine.write_storage(
            "subject:1",
            None,
            ORIGINAL,
            ekdys_storage::Compression::Disabled
        ),
        Ok(1)
    );
    let payload: Vec<u8> = (0..65_536).map(|index| (index % 251) as u8).collect();
    let upload = begin(&mut engine, "subject:1", 7, payload.len(), Some(1));
    let original_hash = fixture.database_hash();
    for (index, chunk) in payload.chunks(4_096).enumerate() {
        let request = append_request(&engine, "subject:1", upload, index * 4_096, chunk);
        let response = dispatch(&mut engine, "subject:1", 7, &request);
        if index < 15 {
            assert_eq!(response["status"], "staged");
            assert_eq!(response["nextOffset"], (index + 1) * 4_096);
            assert_record(&mut engine, "subject:1", 1, ORIGINAL);
            assert_eq!(fixture.database_hash(), original_hash);
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        } else {
            assert_eq!(
                response,
                json!({"version":1,"kind":"upload_result","id":request["id"],
                "uploadId":upload,"status":"committed","code":"storage_committed","recordRevision":"2"})
            );
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_record(&mut engine, "subject:1", 2, &payload);
    let empty = begin(&mut engine, "subject:2", 8, 0, None);
    let request = append_request(&engine, "subject:2", empty, 0, b"");
    assert_eq!(
        dispatch(&mut engine, "subject:2", 8, &request)["status"],
        "committed"
    );
    assert_record(&mut engine, "subject:2", 3, b"");
    engine.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn malformed_out_of_order_repeated_and_cancelled_uploads_release_the_candidate_without_writes() {
    let fixture = Fixture::new();
    let mut engine = upload_engine(&fixture, Arc::new(selected));
    for mode in [
        "offset",
        "short",
        "noncanonical",
        "padding",
        "concatenated",
        "extra",
        "repeated",
        "duplicate_begin",
        "cancel",
    ] {
        let size = if mode == "concatenated" { 4 } else { 1 };
        let upload = begin(&mut engine, "subject:1", 7, size, None);
        let mut request = append_request(&engine, "subject:1", upload, 0, b"a");
        let connection = 7;
        let expected = match mode {
            "offset" => {
                request["offset"] = json!(1);
                "invalid_upload_chunk"
            }
            "short" => {
                request["value"] = json!("");
                "invalid_upload_chunk"
            }
            "noncanonical" => {
                request["value"] = json!("YR==");
                "invalid_upload_chunk"
            }
            "padding" => {
                request["value"] = json!("YQ__");
                "invalid_upload_chunk"
            }
            "concatenated" => {
                request["value"] = json!("AA==AAAA");
                "invalid_upload_chunk"
            }
            "extra" => {
                request["source"] = json!("subject:2");
                "invalid_input"
            }
            "repeated" => {
                request["id"] = json!(upload);
                "request_repeated"
            }
            "duplicate_begin" => {
                request = begin_request(&engine, "subject:1", 1, None);
                "upload_in_progress"
            }
            "cancel" => {
                request = envelope(&engine, "subject:1", "cancel");
                request["uploadId"] = json!(upload);
                "upload_cancelled"
            }
            _ => unreachable!(),
        };
        if mode == "extra" {
            assert_eq!(
                dispatch_with(
                    &mut engine,
                    "subject:1",
                    connection,
                    &request,
                    &AtomicBool::new(false),
                    Instant::now() + REQUEST_TIMEOUT
                ),
                Err(expected)
            );
        } else {
            assert_eq!(
                dispatch(&mut engine, "subject:1", connection, &request)["code"],
                expected,
                "{mode}"
            );
        }
        assert!(engine.read_storage("subject:1").unwrap().is_none());
        let retry = append_request(&engine, "subject:1", upload, 0, b"a");
        assert_eq!(
            dispatch(&mut engine, "subject:1", 7, &retry)["code"],
            "upload_missing",
            "{mode}"
        );
    }
    let fresh = begin(&mut engine, "subject:1", 7, 1, None);
    let request = append_request(&engine, "subject:1", fresh, 0, b"a");
    assert_eq!(
        dispatch(&mut engine, "subject:1", 7, &request)["status"],
        "committed"
    );
    assert_record(&mut engine, "subject:1", 1, b"a");
    engine.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn late_messages_leave_the_current_upload_with_its_owner() {
    let fixture = Fixture::new();
    let mut engine = upload_engine(&fixture, Arc::new(selected));
    let subject = "subject:1";
    let old = begin(&mut engine, subject, 7, 1, None);
    engine.discard_connection_upload(1, 7);
    let current = begin(&mut engine, subject, 8, 1, None);
    for (connection, upload) in [(7, current), (8, old)] {
        let append = append_request(&engine, subject, upload, 0, b"x");
        assert_eq!(
            dispatch(&mut engine, subject, connection, &append)["code"],
            "upload_missing"
        );
        let mut cancel = envelope(&engine, subject, "cancel");
        cancel["uploadId"] = json!(upload);
        assert_eq!(
            dispatch(&mut engine, subject, connection, &cancel)["code"],
            "upload_missing"
        );
        assert_eq!(
            dispatch(&mut engine, subject, connection, &cancel)["code"],
            "request_repeated"
        );
    }
    engine.discard_connection_upload(1, 7);
    assert!(engine.read_storage(subject).unwrap().is_none());
    let append = append_request(&engine, subject, current, 0, b"y");
    assert_eq!(
        dispatch(&mut engine, subject, 8, &append)["status"],
        "committed"
    );
    assert_record(&mut engine, subject, 1, b"y");
    engine.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn final_selector_changes_failures_and_closed_requests_cannot_modify_records() {
    for mode in ["target", "expected", "size", "failure", "closed", "current"] {
        let fixture = Fixture::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let closed = Arc::new(AtomicBool::new(false));
        let close_during = closed.clone();
        let mut engine = upload_engine(
            &fixture,
            Arc::new(move |input| {
                let raw = selected(input)?;
                if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Ok(raw);
                }
                let mut target = parse_json(&raw).unwrap();
                match mode {
                    "target" => target["record"] = json!("subject:2"),
                    "expected" => target["expected"] = json!("2"),
                    "size" => target["totalBytes"] = json!(2),
                    "failure" => return Err("synthetic_selector_failure".into()),
                    "closed" => close_during.store(true, Ordering::Release),
                    "current" => {}
                    _ => unreachable!(),
                }
                Ok(target.to_string())
            }),
        );
        assert_eq!(
            engine.write_storage(
                "subject:1",
                None,
                ORIGINAL,
                ekdys_storage::Compression::Disabled
            ),
            Ok(1)
        );
        let upload = begin(&mut engine, "subject:1", 7, 1, Some(1));
        let request = append_request(&engine, "subject:1", upload, 0, b"a");
        let expires = Instant::now() + REQUEST_TIMEOUT;
        let shutdown = AtomicBool::new(false);
        let current = || {
            if mode == "current" {
                Err("current_unavailable")
            } else {
                Ok(())
            }
        };
        let control =
            RequestControl::new(&closed, expires, &shutdown, expires).with_commit(&current);
        let DispatchResult::Upload(result) = engine
            .dispatch_connection("subject:1", 7, &request.to_string(), &control)
            .unwrap()
        else {
            panic!("expected upload result")
        };
        let result = serde_json::to_value(result).unwrap();
        let expected = match mode {
            "failure" => "synthetic_selector_failure",
            "closed" => "session_closed",
            "current" => "current_unavailable",
            _ => "upload_selection_changed",
        };
        assert_eq!(result["code"], expected, "{mode}");
        assert_record(&mut engine, "subject:1", 1, ORIGINAL);
        assert!(engine.read_storage("subject:2").unwrap().is_none());
        assert!(engine.uploads.is_empty());
        engine.close_storage().unwrap();
        fixture.assert_encrypted();
    }
}

#[test]
fn original_request_deadline_and_input_tokens_cannot_be_refreshed_between_chunks() {
    let fixture = Fixture::new();
    let mut engine = upload_engine(&fixture, Arc::new(selected));
    let request = begin_request(&engine, "subject:1", 8_192, None);
    let upload = request["id"].as_u64().unwrap();
    let deadline = Instant::now() + Duration::from_millis(100);
    assert_eq!(
        dispatch_with(
            &mut engine,
            "subject:1",
            7,
            &request,
            &AtomicBool::new(false),
            deadline
        )
        .unwrap()["status"],
        "staged"
    );
    let request = append_request(&engine, "subject:1", upload, 0, &[1; 4_096]);
    assert_eq!(
        dispatch(&mut engine, "subject:1", 7, &request)["status"],
        "staged"
    );
    thread::sleep(deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
    let request = append_request(&engine, "subject:1", upload, 4_096, &[2; 4_096]);
    assert_eq!(
        dispatch(&mut engine, "subject:1", 7, &request)["code"],
        "request_expired"
    );
    for idle in [false, true] {
        let upload = begin(&mut engine, "subject:1", 7, 1, None);
        engine.input_revision += 1;
        if idle {
            engine.prune_uploads();
        }
        let request = append_request(&engine, "subject:1", upload, 0, b"a");
        assert_eq!(
            dispatch(&mut engine, "subject:1", 7, &request)["code"],
            if idle {
                "upload_missing"
            } else {
                "stale_revision"
            }
        );
    }
    let upload = begin(&mut engine, "subject:1", 7, 1, None);
    engine.view.as_mut().unwrap()["input"]["id"] = json!("changed");
    engine.prune_uploads();
    assert!(!engine.uploads.contains_key(&0));
    let request = append_request(&engine, "subject:1", upload, 0, b"a");
    assert_eq!(
        dispatch(&mut engine, "subject:1", 7, &request)["code"],
        "upload_missing"
    );
    assert!(engine.read_storage("subject:1").unwrap().is_none());
    engine.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn authorization_and_storage_owner_changes_wipe_staged_uploads_before_recovery() {
    let fixture = Fixture::new();
    let mut engine = upload_engine(&fixture, Arc::new(selected));
    for mode in [
        "revoke",
        "reapprove",
        "stop",
        "lock",
        "reopen",
        "unlock_attempt",
        "create_attempt",
        "handoff_attempt",
    ] {
        let upload = begin(&mut engine, "subject:1", 7, 1, None);
        match mode {
            "revoke" => {
                engine.revoke_application(Capability::StorageWrite).unwrap();
                assert!(!engine.uploads.contains_key(&0));
                engine
                    .approve_application(Capability::StorageWrite)
                    .unwrap();
            }
            "reapprove" => engine
                .approve_application(Capability::StorageWrite)
                .unwrap(),
            "stop" => {
                engine.control("stop app").unwrap();
                start_application(&mut engine);
            }
            "lock" => {
                engine.control("lock authorization").unwrap();
                engine.control("unlock authorization").unwrap();
                start_application(&mut engine);
                for capability in [Capability::StorageRead, Capability::StorageWrite] {
                    engine.approve_application(capability).unwrap();
                }
                engine.unlock_storage(fixture.key()).unwrap();
            }
            "reopen" => {
                engine.close_storage().unwrap();
                engine
                    .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
                    .unwrap();
            }
            "unlock_attempt" => {
                assert!(engine.unlock_storage(fixture.key()).is_err());
            }
            "create_attempt" => {
                assert_eq!(
                    engine.create_storage(
                        &fixture.database(),
                        fixture.key(),
                        fixture.context.clone()
                    ),
                    Err("storage_attached")
                );
            }
            "handoff_attempt" => {
                assert!(
                    engine
                        .handoff_storage(
                            &fixture.directory.join("missing.db"),
                            fixture.key(),
                            &|| false
                        )
                        .is_err()
                );
            }
            _ => unreachable!(),
        }
        assert!(!engine.uploads.contains_key(&0), "{mode}");
        let request = append_request(&engine, "subject:1", upload, 0, b"a");
        assert_eq!(
            dispatch(&mut engine, "subject:1", 7, &request)["code"],
            "upload_missing",
            "{mode}"
        );
        assert!(engine.read_storage("subject:1").unwrap().is_none());
    }
    engine.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn locked_and_retired_stores_refuse_uploads_and_prune_existing_candidates() {
    for locked in [true, false] {
        let fixture = Fixture::new();
        let mut engine = upload_engine(&fixture, Arc::new(selected));
        begin(&mut engine, "subject:1", 7, 1, None);
        let store = engine.storage.as_mut().unwrap();
        if locked {
            store.lock().unwrap();
        } else {
            store.close().unwrap();
        }
        engine.prune_uploads();
        assert!(!engine.uploads.contains_key(&0));
        let request = begin_request(&engine, "subject:1", 1, None);
        let result = dispatch(&mut engine, "subject:1", 7, &request);
        assert_eq!(result["status"], "rejected");
        assert_eq!(
            result["code"],
            if locked {
                "storage_locked"
            } else {
                "storage_unavailable"
            }
        );
        assert!(!engine.uploads.contains_key(&0));
        if locked {
            engine.unlock_storage(fixture.key()).unwrap();
        } else {
            engine.close_storage().unwrap();
            engine
                .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
                .unwrap();
        }
        let fresh = begin(&mut engine, "subject:1", 7, 1, None);
        let request = append_request(&engine, "subject:1", fresh, 0, b"a");
        assert_eq!(
            dispatch(&mut engine, "subject:1", 7, &request)["status"],
            "committed"
        );
        assert_record(&mut engine, "subject:1", 1, b"a");
        engine.close_storage().unwrap();
        fixture.assert_encrypted();
    }
}
