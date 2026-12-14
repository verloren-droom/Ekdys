//! Application data journeys common to the portable and SQLCipher builds.
use super::*;

fn temporary_engine() -> Engine {
    let app = application();
    let mut manifest = serde_json::to_value(app.manifest()).unwrap();
    for capability in [Capability::RecordRead, Capability::RecordWrite] {
        manifest["permissions"].as_array_mut().unwrap().push(json!({
            "capability": capability, "scope": "self",
            "purpose": "Temporary drafts", "required": false,
        }));
    }
    let app = admitted_package(&manifest.to_string(), app.source());
    let evaluate: Arc<Evaluation> = Arc::new(|_, input, _, _| {
        let input_value = parse_json(input).unwrap();
        if let Some(request) = input_value.get("request") {
            return Ok(request["value"].as_str().unwrap().to_owned());
        }
        Ok(application_output(input))
    });
    crate::test_support::engine(
        app,
        None,
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
    )
    .unwrap()
}

fn request(engine: &Engine, subject: &str, selection: Value) -> String {
    json!({
        "version": 1, "kind": "data", "id": engine.request_floor(subject).unwrap() + 1,
        "revision": engine.revision(), "inputRevision": engine.input_revision(),
        "action": "append", "value": selection.to_string(),
    })
    .to_string()
}

fn dispatch(engine: &mut Engine, subject: &str, action: Value) -> Value {
    let input = request(engine, subject, action);
    let DispatchResult::Data(data) = engine.dispatch(subject, &input).unwrap() else {
        panic!("expected a data receipt")
    };
    serde_json::to_value(data).unwrap()
}

fn read() -> Value {
    json!({"dataVersion":1,"operation":"read_temporary","record":"draft:one"})
}

fn write(expected: Option<&str>, text: &str) -> Value {
    json!({"dataVersion":1,"operation":"write_temporary","record":"draft:one","expected":expected,"value":text})
}

#[test]
fn temporary_grants_and_records_are_independent_by_operation_subject_and_lifetime() {
    let mut engine = temporary_engine();
    let first = "subject:1";
    let other = "subject:2";
    assert_eq!(
        dispatch(&mut engine, first, read())["code"],
        "permission_denied"
    );
    assert_eq!(
        dispatch(&mut engine, first, write(None, "a"))["code"],
        "permission_denied"
    );
    engine.approve_application(Capability::RecordWrite).unwrap();
    assert_eq!(
        dispatch(&mut engine, first, write(None, "草稿")),
        json!({"version":1,"kind":"data_result","id":3,"status":"committed",
        "operation":"write_temporary","revision":"1","value":null})
    );
    assert_eq!(
        dispatch(&mut engine, first, read())["code"],
        "permission_denied"
    );
    engine.approve_application(Capability::RecordRead).unwrap();
    assert_eq!(
        dispatch(&mut engine, other, read()),
        json!({"version":1,"kind":"data_result","id":1,"status":"read",
        "operation":"read_temporary","revision":null,"value":null})
    );
    assert_eq!(
        dispatch(&mut engine, other, write(None, "other"))["revision"],
        "1"
    );
    for expected in [None, Some("2")] {
        assert_eq!(
            dispatch(&mut engine, first, write(expected, "old"))["code"],
            "storage_revision_conflict"
        );
    }
    assert_eq!(dispatch(&mut engine, first, read())["value"], "草稿");
    assert_eq!(
        dispatch(&mut engine, first, write(Some("1"), ""))["revision"],
        "2"
    );
    engine.revoke_application(Capability::RecordWrite).unwrap();
    assert_eq!(
        dispatch(&mut engine, first, write(Some("2"), "denied"))["code"],
        "permission_denied"
    );
    assert_eq!(dispatch(&mut engine, first, read())["value"], "");
    assert_eq!(dispatch(&mut engine, other, read())["value"], "other");
    engine.control("stop app").unwrap();
    engine.control("start app").unwrap();
    assert_eq!(
        dispatch(&mut engine, other, read())["revision"],
        Value::Null
    );
    engine.approve_application(Capability::RecordWrite).unwrap();
    assert_eq!(
        dispatch(&mut engine, first, write(None, "new"))["revision"],
        "1"
    );
    engine.control("lock authorization").unwrap();
    engine.control("unlock authorization").unwrap();
    engine.approve_application(Capability::AppHandle).unwrap();
    engine.approve_application(Capability::RecordRead).unwrap();
    engine.control("start app").unwrap();
    let fresh = dispatch(&mut engine, first, read());
    assert_eq!(fresh["status"], "read");
    assert_eq!(fresh["value"], Value::Null);
}

#[test]
fn temporary_selection_checks_actor_ticket_and_session_before_commit_or_delivery() {
    let mut engine = temporary_engine();
    let subject = "subject:1";
    let open = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(1);
    let control = RequestControl::new(&open, deadline, &open, deadline);
    engine.approve_application(Capability::RecordRead).unwrap();
    engine.approve_application(Capability::RecordWrite).unwrap();
    let input = request(&engine, subject, write(None, "abandoned"));
    let Ok((pending, job)) = engine
        .prepare_data_connection(subject, &input, &control)
        .unwrap()
        .unwrap()
        .into_evaluation()
    else {
        panic!("expected a selector")
    };
    let evaluated = job.execute(&|| false);
    engine.revoke_application(Capability::RecordWrite).unwrap();
    engine.approve_application(Capability::RecordWrite).unwrap();
    let stale = engine.finish_prepared_data(pending, evaluated, Some(&control));
    assert_eq!(serde_json::to_value(stale).unwrap()["code"], "stale_ticket");
    let closed = control.with_commit(&|| Err("session_closed"));
    for action in [write(None, "late"), read()] {
        let raw = request(&engine, subject, action);
        let DispatchResult::Data(result) =
            engine.dispatch_connected(subject, &raw, &closed).unwrap()
        else {
            panic!("expected rejection")
        };
        assert_eq!(
            serde_json::to_value(result).unwrap()["code"],
            "session_closed"
        );
    }
    assert_eq!(
        dispatch(&mut engine, subject, write(None, "current"))["revision"],
        "1"
    );
    let raw = request(&engine, subject, write(Some("1"), "late"));
    let DispatchResult::Data(result) = engine.dispatch_connected(subject, &raw, &closed).unwrap()
    else {
        panic!("expected rejection")
    };
    assert_eq!(
        serde_json::to_value(result).unwrap()["code"],
        "session_closed"
    );
    assert_eq!(dispatch(&mut engine, subject, read())["value"], "current");
}

#[test]
fn temporary_selectors_reject_extra_fields_and_bound_new_entries_without_blocking_updates() {
    let mut engine = temporary_engine();
    let subject = "subject:1";
    engine.approve_application(Capability::RecordWrite).unwrap();
    for field in [
        "source",
        "fileTransferPolicy",
        "offset",
        "totalBytes",
        "guards",
    ] {
        let mut invalid = write(None, "invalid");
        invalid[field] = json!(false);
        assert_eq!(
            dispatch(&mut engine, subject, invalid)["code"],
            "invalid_storage_action"
        );
    }
    for index in 0..16 {
        let mut action = write(None, "draft");
        action["record"] = json!(format!("item_{index}"));
        assert_eq!(
            dispatch(&mut engine, subject, action)["status"],
            "committed"
        );
    }
    assert_eq!(
        dispatch(&mut engine, subject, write(None, "excess"))["code"],
        "storage_quota_exceeded"
    );
    let mut update = write(Some("1"), "updated");
    update["record"] = json!("item_0");
    assert_eq!(dispatch(&mut engine, subject, update)["revision"], "2");
    assert_eq!(
        dispatch(&mut engine, "subject:2", write(None, "other"))["revision"],
        "1"
    );
}
