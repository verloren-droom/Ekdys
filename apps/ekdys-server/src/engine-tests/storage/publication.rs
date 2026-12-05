//! Persisted publication results are not mutable application state or delivery.
use super::*;
use crate::engine::DispatchResult;

#[path = "publication/process_restart.rs"]
mod process_restart;

type Select = dyn Fn(&Value) -> String + Send + Sync;

fn publication_engine(app: Package, select: Arc<Select>, startup: StartupAuthorization) -> Engine {
    let policy = crate::test_support::authorization_policy(&app, None);
    let evaluate: Arc<Evaluation> = Arc::new(move |_, raw, _, _| {
        let value = parse_json(raw).unwrap();
        Ok(if value["publishVersion"] == 1 {
            select(&value)
        } else {
            application_output(raw)
        })
    });
    let mut engine = Engine::new(
        app,
        None,
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
        policy,
        startup,
    )
    .unwrap();
    if startup == StartupAuthorization::Approved {
        for cap in [Capability::StorageRead, Capability::StorageWrite] {
            engine.approve_application(cap).unwrap();
        }
    }
    engine
}

fn publication(engine: &Engine, subject: &str, key: &str, value: Option<&str>) -> Value {
    let mut request = json!({"version":1,"kind":"event","id":engine.request_floor(subject).unwrap()+1,
        "operation":"lookup","key":key});
    if let Some(value) = value {
        request["operation"] = json!("publish");
        request["revision"] = json!(engine.revision().max(1));
        request["inputRevision"] = json!(engine.input_revision().max(1));
        request["action"] = json!("append");
        request["value"] = json!(value);
    }
    request
}

fn result(engine: &mut Engine, subject: &str, request: Value) -> Value {
    match engine.dispatch(subject, &request.to_string()).unwrap() {
        DispatchResult::Publication(result) => serde_json::to_value(result).unwrap(),
        _ => panic!("publication entered the memory event or mutable record path"),
    }
}

fn selected(input: &Value) -> String {
    assert_eq!(input.as_object().unwrap().len(), 2);
    assert_eq!(input["request"].as_object().unwrap().len(), 4);
    json!({"publishVersion":1,"topic":"updated","payload":{"value":input["request"]["value"]}})
        .to_string()
}

#[test]
fn publication_same_key_conflict_reapproval_and_new_owner_never_reexecute_the_committed_declaration()
 {
    let fixture = Fixture::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let mut engine = publication_engine(
        storage_application(),
        Arc::new(move |input| {
            counted.fetch_add(1, Ordering::SeqCst);
            selected(input)
        }),
        StartupAuthorization::Approved,
    );
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let state = (
        engine.state.clone(),
        engine.view.clone(),
        engine.revision(),
        engine.input_revision(),
    );
    let key = "1234567890abcdef1234567890abcdef";
    let request = publication(&engine, "subject:1", key, None);
    assert_eq!(
        result(&mut engine, "subject:1", request)["status"],
        "missing"
    );
    let request = publication(
        &engine,
        "subject:1",
        key,
        Some("synthetic durable declaration"),
    );
    let committed = result(&mut engine, "subject:1", request);
    assert_eq!(committed["status"], "committed");
    assert_eq!(committed["duplicate"], false);
    // The caller discards this receipt, then explicitly reconciles with a new
    // request ID and the original key. No transport loss is claimed here.
    let mut request = publication(
        &engine,
        "subject:1",
        key,
        Some("synthetic durable declaration"),
    );
    request["inputRevision"] = json!(9999);
    assert_eq!(result(&mut engine, "subject:1", request)["duplicate"], true);
    let request = publication(&engine, "subject:1", key, Some("changed logical request"));
    assert_eq!(
        result(&mut engine, "subject:1", request)["code"],
        "publication_conflict"
    );
    engine.revoke_application(Capability::StorageRead).unwrap();
    let request = publication(
        &engine,
        "subject:1",
        key,
        Some("synthetic durable declaration"),
    );
    assert_eq!(
        result(&mut engine, "subject:1", request)["code"],
        "permission_denied"
    );
    engine.approve_application(Capability::StorageRead).unwrap();
    let request = publication(&engine, "subject:2", key, None);
    assert_eq!(
        result(&mut engine, "subject:2", request)["status"],
        "missing"
    );
    let request = publication(&engine, "subject:1", key, None);
    let found = result(&mut engine, "subject:1", request);
    assert_eq!(found["status"], "found");
    assert_eq!(found["payload"]["value"], "synthetic durable declaration");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    engine.revoke_application(Capability::StorageWrite).unwrap();
    let request = publication(
        &engine,
        "subject:1",
        "22222222222222222222222222222222",
        Some("write approval is required before selection"),
    );
    let denied = result(&mut engine, "subject:1", request);
    engine
        .approve_application(Capability::StorageWrite)
        .unwrap();
    assert_eq!(
        state,
        (
            engine.state.clone(),
            engine.view.clone(),
            engine.revision(),
            engine.input_revision()
        )
    );
    assert_eq!(engine.queue.len(), 0);
    assert_eq!(engine.metrics.accepted, 0);
    engine.close_storage().unwrap();
    drop(engine);
    assert_eq!(denied["code"], "permission_denied");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "a new publication without write approval must not execute the selector"
    );

    let mut fresh = publication_engine(
        storage_application(),
        Arc::new(|_| panic!("stored publication must not execute again")),
        StartupAuthorization::AwaitingConsent,
    );
    fresh
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let request = publication(&fresh, "subject:1", key, None);
    assert_eq!(
        result(&mut fresh, "subject:1", request)["code"],
        "plugin_disabled"
    );
    fresh.approve_application(Capability::AppHandle).unwrap();
    fresh.control("start app").unwrap();
    fresh.approve_application(Capability::StorageRead).unwrap();
    let request = publication(&fresh, "subject:1", key, None);
    assert_eq!(
        result(&mut fresh, "subject:1", request)["payload"],
        found["payload"]
    );
    // Read approval suffices to confirm an existing publication; it grants no
    // new write. The original key survives a fresh Engine's request-number reset.
    let request = publication(
        &fresh,
        "subject:1",
        key,
        Some("synthetic durable declaration"),
    );
    assert_eq!(result(&mut fresh, "subject:1", request)["duplicate"], true);
    fresh.close_storage().unwrap();
}

#[test]
fn publication_closed_connections_invalid_outputs_and_full_quota_refuse_then_valid_work_recovers() {
    let fixture = Fixture::new();
    let closed = Arc::new(AtomicBool::new(false));
    let observed = closed.clone();
    let mode = Arc::new(AtomicUsize::new(0));
    let selected_mode = mode.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let mut engine = publication_engine(
        storage_application(),
        Arc::new(move |input| {
            counter.fetch_add(1, Ordering::SeqCst);
            match selected_mode.load(Ordering::SeqCst) {
                0 => {
                    observed.store(true, Ordering::Release);
                    selected(input)
                }
                1 => "{\"publishVersion\":1,\"topic\":\"updated\",\"payload\":null,\"extra\":1}"
                    .into(),
                2 => json!({"publishVersion":1,"topic":"updated","payload":"x".repeat(2047)})
                    .to_string(),
                _ => selected(input),
            }
        }),
        StartupAuthorization::Approved,
    );
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let key = "11111111111111111111111111111111";
    let request = publication(&engine, "subject:1", key, Some("cancelled"));
    let result = engine
        .dispatch_connected(
            "subject:1",
            &request.to_string(),
            &RequestControl::new(
                &closed,
                Instant::now() + Duration::from_secs(3),
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            ),
        )
        .unwrap();
    let DispatchResult::Publication(result) = result else {
        panic!("unexpected event result")
    };
    assert_eq!(
        serde_json::to_value(result).unwrap()["code"],
        "session_closed"
    );
    closed.store(false, Ordering::Release);
    for selection in [1, 2] {
        mode.store(selection, Ordering::SeqCst);
        let request = publication(&engine, "subject:1", key, Some("invalid output"));
        assert_eq!(
            self::result(&mut engine, "subject:1", request)["code"],
            "invalid_publication_output"
        );
    }
    mode.store(3, Ordering::SeqCst);
    let request = publication(&engine, "subject:1", key, None);
    assert_eq!(
        self::result(&mut engine, "subject:1", request)["status"],
        "missing"
    );
    for digit in ['1', '2', '3', '4'] {
        let key = digit.to_string().repeat(32);
        let request = publication(&engine, "subject:1", &key, Some("bounded journal"));
        assert_eq!(
            self::result(&mut engine, "subject:1", request)["duplicate"],
            false
        );
    }
    let request = publication(&engine, "subject:1", &"5".repeat(32), Some("over capacity"));
    let executions = calls.load(Ordering::SeqCst);
    assert_eq!(
        self::result(&mut engine, "subject:1", request)["code"],
        "storage_quota_exceeded"
    );
    let request = publication(&engine, "subject:1", key, Some("bounded journal"));
    assert_eq!(
        self::result(&mut engine, "subject:1", request)["duplicate"],
        true
    );
    engine.close_storage().unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        executions,
        "a full journal must refuse new selection and still confirm committed keys"
    );
}

#[test]
fn publication_strict_frames_and_invalid_stored_bindings_refuse_before_a_new_valid_event() {
    let fixture = Fixture::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let mut engine = publication_engine(
        storage_application(),
        Arc::new(move |input| {
            counter.fetch_add(1, Ordering::SeqCst);
            let payload = if input["request"]["value"] == "floating payload" {
                json!(vec![0.000001; 300])
            } else {
                // Exactly 2048 UTF-8 bytes including JSON quotes.
                json!("界".repeat(682))
            };
            json!({"publishVersion":1,"topic":"updated","payload":payload}).to_string()
        }),
        StartupAuthorization::Approved,
    );
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let key = "1234567890abcdef1234567890abcdef";
    let valid = publication(&engine, "subject:1", key, Some("valid bounded event"));
    for (field, value) in [
        ("key", json!("0".repeat(32))),
        ("key", json!("A".repeat(32))),
        ("operation", json!("delete")),
        ("id", json!(0)),
        ("id", json!(1.5)),
        ("version", json!(2)),
        ("unexpected", Value::Null),
    ] {
        let mut bad = valid.clone();
        bad[field] = value;
        assert_eq!(
            engine.dispatch("subject:1", &bad.to_string()).err(),
            Some("invalid_input")
        );
    }
    let duplicate = valid.to_string().replacen(
        "\"key\":",
        "\"key\":\"1234567890abcdef1234567890abcdef\",\"key\":",
        1,
    );
    assert_eq!(
        engine.dispatch("subject:1", &duplicate).err(),
        Some("invalid_input")
    );
    assert_eq!(engine.request_floor("subject:1"), Ok(0));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // A trusted native caller constructs an authenticated but invalid publication
    // body; this is format rejection, not a claim of injected page corruption.
    let identity = ekdys_storage::EventKey::new(
        *engine.app.sha256(),
        "subject:1",
        crate::encoding::parse_hex(key).unwrap(),
    )
    .unwrap();
    engine.storage.as_mut().unwrap().begin_event_write(&engine.host, &identity,
        br#"{"publicationVersion":1,"packageHash":"0000000000000000000000000000000000000000000000000000000000000000","subject":"subject:1","key":"1234567890abcdef1234567890abcdef","requestHash":"0000000000000000000000000000000000000000000000000000000000000000","topic":"updated","payload":null}"#).unwrap().commit(&engine.host).unwrap();
    let request = publication(&engine, "subject:1", key, None);
    assert_eq!(
        result(&mut engine, "subject:1", request)["code"],
        "publication_record_invalid"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let next = "22222222222222222222222222222222";
    let request = publication(&engine, "subject:1", next, Some("valid bounded event"));
    assert_eq!(
        result(&mut engine, "subject:1", request)["duplicate"],
        false
    );
    let request = publication(&engine, "subject:1", next, None);
    assert_eq!(
        result(&mut engine, "subject:1", request)["payload"],
        "界".repeat(682)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let fractional = "33333333333333333333333333333333";
    let request = publication(&engine, "subject:1", fractional, Some("floating payload"));
    assert_eq!(
        result(&mut engine, "subject:1", request)["duplicate"],
        false
    );
    let request = publication(&engine, "subject:1", fractional, None);
    let found = result(&mut engine, "subject:1", request);
    assert_eq!(found["payload"], json!(vec![0.000001; 300]));
    let compact = serde_json::to_string(&found["payload"]).unwrap();
    assert_eq!(compact.len(), 1501);
    assert!(compact.starts_with("[1e-6,"));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    engine.close_storage().unwrap();
}
