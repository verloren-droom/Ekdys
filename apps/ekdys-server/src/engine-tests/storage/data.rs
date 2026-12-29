//! Public data requests use the original Host, Store and connection boundary.

use super::*;
use crate::engine::DispatchResult;

type DataEvaluation = dyn Fn(&Value) -> Result<String, ServerError> + Send + Sync;

fn selected_action(input: &Value) -> Result<String, ServerError> {
    assert_eq!(input["dataVersion"], 1);
    let request = &input["request"];
    assert_eq!(request.as_object().unwrap().len(), 4);
    let command = parse_json(request["value"].as_str().unwrap()).unwrap();
    if command.get("record").is_some() {
        return Err("synthetic_record_selection_denied".into());
    }
    let mut action = json!({
        "dataVersion":1,
        "operation":command["operation"],
        "record":request["source"],
    });
    if command["operation"] == "write" {
        action["expected"] = command["expected"].clone();
        action["value"] = command["value"].clone();
    } else if command["operation"] == "read_range" {
        for field in ["expected", "offset", "length"] {
            action[field] = command[field].clone();
        }
    }
    Ok(action.to_string())
}

fn data_engine(
    startup: StartupAuthorization,
    with_extension: bool,
    data_evaluation: Arc<DataEvaluation>,
) -> Engine {
    let app = storage_application();
    let extension = with_extension.then(extension);
    let policy = crate::test_support::authorization_policy(&app, extension.as_ref());
    let original = evaluator();
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancellation, report| {
        let decoded = parse_json(input).unwrap();
        if decoded.get("dataVersion").is_some() {
            data_evaluation(&decoded)
        } else {
            original(source, input, cancellation, report)
        }
    });
    let mut engine = Engine::new(
        app,
        extension,
        Duration::from_secs(900),
        evaluate,
        crate::test_support::subject_ids(),
        policy,
        startup,
    )
    .unwrap();
    if startup == StartupAuthorization::Approved {
        for capability in [Capability::StorageRead, Capability::StorageWrite] {
            engine.approve_application(capability).unwrap();
        }
    }
    engine
}

fn request(engine: &Engine, subject: &str, command: &Value) -> (u64, String) {
    let id = engine.request_floor(subject).unwrap() + 1;
    let raw = json!({
        "version":1,"kind":"data","id":id,
        "revision":engine.revision().max(1),
        "inputRevision":engine.input_revision().max(1),
        "action":"append","value":command.to_string(),
    })
    .to_string();
    (id, raw)
}

fn dispatch(engine: &mut Engine, subject: &str, command: Value) -> Value {
    let (_, raw) = request(engine, subject, &command);
    match engine.dispatch(subject, &raw).unwrap() {
        DispatchResult::Data(result) => serde_json::to_value(result).unwrap(),
        DispatchResult::Event(_) | DispatchResult::Publication(_) | DispatchResult::Upload(_) => {
            panic!("data request entered the memory event path")
        }
    }
}

fn read_result(id: u64, revision: Option<&str>, value: Option<&str>) -> Value {
    json!({"version":1,"kind":"data_result","id":id,"status":"read",
           "operation":"read","revision":revision,"value":value})
}

fn committed(id: u64, revision: &str) -> Value {
    json!({"version":1,"kind":"data_result","id":id,"status":"committed",
           "operation":"write","revision":revision,"value":null})
}

fn rejected(id: u64, code: &str) -> Value {
    json!({"version":1,"kind":"data_result","id":id,"status":"rejected","code":code})
}

#[test]
fn revoked_or_cancelled_publication_rolls_back_writes_and_transforms() {
    for operation in ["write", "transform"] {
        let fixture = Fixture::new();
        let mut engine = data_engine(
            StartupAuthorization::Approved,
            false,
            Arc::new(move |input| {
                let output = if input.get("record").is_some() {
                    json!({"dataVersion":1,"value":"committed","response":"done"})
                } else if operation == "transform" {
                    json!({"dataVersion":1,"operation":"transform","record":RECORD})
                } else {
                    json!({"dataVersion":1,"operation":"write","record":RECORD,
                           "expected":null,"value":"committed"})
                };
                Ok(output.to_string())
            }),
        );
        engine
            .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
            .unwrap();
        let retained = fixture.database_hash();
        let shutdown = AtomicBool::new(false);
        for failure in [
            Some("account_session_revoked"),
            Some("session_closed"),
            None,
        ] {
            let closed = AtomicBool::new(false);
            let publish = || {
                if failure == Some("account_session_revoked") {
                    return Err("account_session_revoked");
                }
                // A successful owner check can race a stop before commit.
                if failure == Some("session_closed") {
                    closed.store(true, Ordering::Release);
                }
                Ok(())
            };
            let deadline = Instant::now() + Duration::from_secs(3);
            let control = RequestControl::new(&closed, deadline, &shutdown, deadline)
                .with_data_checks(&|| Ok(()), &publish);
            let id = engine.request_floor("subject:1").unwrap() + 1;
            let result = engine
                .dispatch_selected_data("subject:1", APPLICATION, "append", operation, &control)
                .unwrap();
            let result = serde_json::to_value(result).unwrap();
            if let Some(code) = failure {
                assert_eq!(result, rejected(id, code));
                assert_eq!(fixture.database_hash(), retained);
                assert!(engine.read_storage(RECORD).unwrap().is_none());
            } else {
                assert_eq!(result["status"], "committed");
                assert_eq!(result["operation"], operation);
                let record = engine.read_storage(RECORD).unwrap().unwrap();
                assert_eq!(record.revision, 1);
                assert_eq!(record.value.as_slice(), b"committed");
            }
        }
        engine.close_storage().unwrap();
        fixture.assert_encrypted();
    }
}

#[test]
fn unavailable_data_store_refuses_before_selection_and_fresh_operations_recover() {
    let mut completed = Vec::new();
    for deferred in [false, true] {
        for retired in [false, true] {
            let fixture = Fixture::new();
            let calls = Arc::new(AtomicUsize::new(0));
            let observed = Arc::clone(&calls);
            let mut engine = data_engine(
                StartupAuthorization::Approved,
                false,
                Arc::new(move |input| {
                    observed.fetch_add(1, Ordering::SeqCst);
                    selected_action(input)
                }),
            );
            engine
                .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
                .unwrap();
            engine
                .write_storage(
                    "subject:1",
                    None,
                    ORIGINAL,
                    ekdys_storage::Compression::Disabled,
                )
                .unwrap();
            let store = engine.storage.as_mut().unwrap();
            if retired {
                store.close().unwrap();
            } else {
                // A trusted controller can lock Store independently of Host;
                // its unchanged AppHandle must not admit useless computation.
                store.lock().unwrap();
            }
            let closed = AtomicBool::new(false);
            let shutdown = AtomicBool::new(false);
            let now = Instant::now();
            let control = RequestControl::new(
                &closed,
                now + Duration::from_secs(3),
                &shutdown,
                now + Duration::from_secs(1),
            );
            let mut rejected_results = Vec::new();
            for command in [
                json!({"operation":"read"}),
                json!({"operation":"read_range","expected":"1","offset":0,"length":8}),
                json!({"operation":"write","expected":"1","value":"must not write"}),
            ] {
                let (id, raw) = request(&engine, "subject:1", &command);
                let result = if deferred {
                    match engine
                        .prepare_data_connection("subject:1", &raw, &control)
                        .unwrap()
                        .unwrap()
                        .into_evaluation()
                    {
                        Ok((pending, job)) => engine.finish_prepared_data(
                            pending,
                            job.execute(&|| false),
                            Some(&control),
                        ),
                        Err(result) => result,
                    }
                } else {
                    let DispatchResult::Data(result) = engine.dispatch("subject:1", &raw).unwrap()
                    else {
                        panic!("data request entered another dispatcher")
                    };
                    result
                };
                rejected_results.push((id, serde_json::to_value(result).unwrap()));
                assert_eq!(engine.request_floor("subject:1"), Ok(id));
            }
            let rejected_calls = calls.load(Ordering::SeqCst);
            if retired {
                engine.close_storage().unwrap();
                engine
                    .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
                    .unwrap();
            } else {
                engine.unlock_storage(fixture.key()).unwrap();
            }
            let record = engine.read_storage("subject:1").unwrap().unwrap();
            assert_eq!(record.revision, 1);
            assert_eq!(record.value.as_slice(), ORIGINAL);
            let (id, _) = request(&engine, "subject:1", &json!({"operation":"read"}));
            assert_eq!(
                dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
                read_result(id, Some("1"), Some(std::str::from_utf8(ORIGINAL).unwrap()))
            );
            assert_eq!(
                dispatch(
                    &mut engine,
                    "subject:1",
                    json!({"operation":"write","expected":"1","value":"fresh data recovery"}),
                ),
                committed(id + 1, "2")
            );
            assert_eq!(calls.load(Ordering::SeqCst), rejected_calls + 2);
            let record = engine.read_storage("subject:1").unwrap().unwrap();
            assert_eq!(record.revision, 2);
            assert_eq!(record.value.as_slice(), b"fresh data recovery");
            engine.close_storage().unwrap();
            fixture.assert_encrypted();
            completed.push((deferred, retired, rejected_calls, rejected_results));
        }
    }
    // Every original owner is explicitly closed before reporting the old-code
    // regression; later success must not hide wasted rejected computations.
    for (deferred, retired, rejected_calls, results) in completed {
        let code = if retired {
            "storage_unavailable"
        } else {
            "storage_locked"
        };
        for (id, result) in results {
            assert_eq!(result, rejected(id, code));
        }
        assert_eq!(
            rejected_calls, 0,
            "unavailable Store executed data selectors: deferred={deferred}, retired={retired}"
        );
    }
}

#[test]
fn prepared_data_reapproval_cannot_resurrect_an_inflight_write_and_fresh_requests_recover() {
    let fixture = Fixture::new();
    let (entered, observed) = mpsc::sync_channel(1);
    let (release, gate) = mpsc::sync_channel(1);
    let gate = Mutex::new(gate);
    let evaluation: Arc<DataEvaluation> = Arc::new(move |input| {
        let command = parse_json(input["request"]["value"].as_str().unwrap()).unwrap();
        if command["gate"] == true {
            entered.send(()).unwrap();
            gate.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3))
                .unwrap();
        }
        selected_action(input)
    });
    let mut engine = data_engine(StartupAuthorization::Approved, false, evaluation);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    engine
        .write_storage(
            "subject:1",
            None,
            ORIGINAL,
            ekdys_storage::Compression::Disabled,
        )
        .unwrap();
    let retained = fixture.database_hash();
    let closed = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let now = Instant::now();
    let control = RequestControl::new(
        &closed,
        now + Duration::from_secs(3),
        &shutdown,
        now + Duration::from_secs(1),
    );
    let (id, raw) = request(
        &engine,
        "subject:1",
        &json!({"operation":"write","expected":"1","value":"must not commit","gate":true}),
    );
    let prepared = engine
        .prepare_data_connection("subject:1", &raw, &control)
        .unwrap()
        .unwrap();
    let Ok((pending, job)) = prepared.into_evaluation() else {
        panic!("valid data request did not produce an evaluator job")
    };
    assert_eq!(engine.request_floor("subject:1"), Ok(id));
    let evaluated = thread::scope(|scope| {
        let owner = scope.spawn(move || job.execute(&|| false));
        observed.recv_timeout(Duration::from_secs(3)).unwrap();
        engine.revoke_application(Capability::StorageWrite).unwrap();
        engine
            .approve_application(Capability::StorageWrite)
            .unwrap();
        release.send(()).unwrap();
        owner.join().unwrap()
    });
    let result = engine.finish_prepared_data(pending, evaluated, Some(&control));
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        rejected(id, "stale_ticket")
    );
    assert_eq!(fixture.database_hash(), retained);
    let record = engine.read_storage("subject:1").unwrap().unwrap();
    assert_eq!(record.revision, 1);
    assert_eq!(record.value.as_slice(), ORIGINAL);
    let repeated = engine
        .prepare_data_connection("subject:1", &raw, &control)
        .unwrap()
        .unwrap();
    let Err(repeated) = repeated.into_evaluation() else {
        panic!("a spent request ID produced a second evaluator job")
    };
    assert_eq!(
        serde_json::to_value(repeated).unwrap(),
        rejected(id, "request_repeated")
    );
    assert_eq!(
        dispatch(
            &mut engine,
            "subject:1",
            json!({"operation":"write","expected":"1","value":"fresh recovery"}),
        ),
        committed(id + 1, "2")
    );
    engine.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn prepared_data_requires_exact_state_and_final_stop_even_after_successful_evaluation() {
    let fixture = Fixture::new();
    let mut engine = data_engine(
        StartupAuthorization::Approved,
        false,
        Arc::new(selected_action),
    );
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    engine
        .write_storage(
            "subject:1",
            None,
            ORIGINAL,
            ekdys_storage::Compression::Disabled,
        )
        .unwrap();
    // A declaration-bound display may change while its input declaration stays valid.
    engine.view.as_mut().unwrap()["inputBinding"] = json!("declaration");
    let original_evaluate = Arc::clone(&engine.evaluate);
    engine.evaluate = Arc::new(move |source, input, cancellation, report| {
        let raw = original_evaluate(source, input, cancellation, report)?;
        let mut output = parse_json(&raw).unwrap();
        if output.get("eventVersion").is_some() {
            output["view"]["inputBinding"] = json!("declaration");
        }
        Ok(output.to_string())
    });
    let closed = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    for change_state in [true, false] {
        let retained = fixture.database_hash();
        let now = Instant::now();
        let control = RequestControl::new(
            &closed,
            now + Duration::from_secs(3),
            &shutdown,
            now + Duration::from_secs(1),
        );
        let (id, raw) = request(
            &engine,
            "subject:1",
            &json!({"operation":"write","expected":"1","value":"must not commit"}),
        );
        let prepared = engine
            .prepare_data_connection("subject:1", &raw, &control)
            .unwrap()
            .unwrap();
        let Ok((pending, job)) = prepared.into_evaluation() else {
            panic!("valid data request did not produce an evaluator job")
        };
        let input_revision = engine.input_revision();
        let evaluated = job.execute(&|| false);
        let cancellation = Cancellation::default();
        let expected = if change_state {
            send(
                &mut engine,
                id + 1,
                "new state with the same input declaration",
            )
            .unwrap();
            assert_eq!(engine.input_revision(), input_revision);
            "stale_revision"
        } else {
            // The evaluator already returned success before this stop arrived.
            cancellation.cancel();
            "worker_cancelled"
        };
        let control = control.observe_cancellation(&cancellation);
        let result = engine.finish_prepared_data(pending, evaluated, Some(&control));
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            rejected(id, expected)
        );
        assert_eq!(fixture.database_hash(), retained);
        let record = engine.read_storage("subject:1").unwrap().unwrap();
        assert_eq!(record.revision, 1);
        assert_eq!(record.value.as_slice(), ORIGINAL);
    }
    let fresh_id = engine.request_floor("subject:1").unwrap() + 1;
    assert_eq!(
        dispatch(
            &mut engine,
            "subject:1",
            json!({"operation":"write","expected":"1","value":"fresh recovery"}),
        ),
        committed(fresh_id, "2")
    );
    assert_eq!(
        dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
        read_result(fresh_id + 1, Some("2"), Some("fresh recovery"))
    );
    engine.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn public_data_cas_rejection_reapproval_and_fresh_owner_preserve_the_same_database() {
    let fixture = Fixture::new();
    let path = fixture.database();
    let mut engine = data_engine(
        StartupAuthorization::Approved,
        true,
        Arc::new(selected_action),
    );
    engine
        .create_storage(&path, fixture.key(), fixture.context.clone())
        .unwrap();
    send(&mut engine, 1, "ordinary event before private data").unwrap();
    let retained = (
        engine.state.clone(),
        engine.view.clone(),
        engine.revision(),
        engine.input_revision(),
        engine.queue.len(),
        engine.metrics.accepted,
    );
    let original = std::str::from_utf8(ORIGINAL).unwrap();
    let updated = std::str::from_utf8(UPDATED).unwrap();
    assert_eq!(
        dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
        read_result(2, None, None)
    );
    assert_eq!(
        dispatch(
            &mut engine,
            "subject:1",
            json!({"operation":"write","expected":null,"value":original})
        ),
        committed(3, "1")
    );
    assert_eq!(
        dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
        read_result(4, Some("1"), Some(original))
    );
    assert_eq!(
        dispatch(
            &mut engine,
            "subject:1",
            json!({"operation":"write","expected":"1","value":updated})
        ),
        committed(5, "2")
    );
    assert_eq!(
        dispatch(
            &mut engine,
            "subject:1",
            json!({"operation":"write","expected":"1","value":original})
        ),
        rejected(6, "storage_revision_conflict")
    );
    engine.revoke_application(Capability::StorageWrite).unwrap();
    assert_eq!(
        dispatch(
            &mut engine,
            "subject:1",
            json!({"operation":"write","expected":"2","value":original})
        ),
        rejected(7, "permission_denied")
    );
    engine
        .approve_application(Capability::StorageWrite)
        .unwrap();
    assert_eq!(
        dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
        read_result(8, Some("2"), Some(updated))
    );
    assert_eq!(
        (
            engine.state.clone(),
            engine.view.clone(),
            engine.revision(),
            engine.input_revision(),
            engine.queue.len(),
            engine.metrics.accepted,
        ),
        retained
    );
    assert_eq!(engine.request_floor("subject:1"), Ok(8));
    engine.close_storage().unwrap();
    drop(engine);
    fixture.assert_encrypted();

    let mut reopened = data_engine(
        StartupAuthorization::AwaitingConsent,
        false,
        Arc::new(selected_action),
    );
    reopened
        .open_storage(&path, fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        dispatch(&mut reopened, "subject:1", json!({"operation":"read"})),
        rejected(1, "plugin_disabled")
    );
    start_application(&mut reopened);
    assert_eq!(
        dispatch(&mut reopened, "subject:1", json!({"operation":"read"})),
        rejected(2, "permission_denied")
    );
    reopened
        .approve_application(Capability::StorageRead)
        .unwrap();
    assert_eq!(
        dispatch(&mut reopened, "subject:1", json!({"operation":"read"})),
        read_result(3, Some("2"), Some(updated))
    );
    assert_eq!(
        dispatch(
            &mut reopened,
            "subject:1",
            json!({"operation":"write","expected":"2","value":original})
        ),
        rejected(4, "permission_denied")
    );
    reopened
        .approve_application(Capability::StorageWrite)
        .unwrap();
    assert_eq!(
        dispatch(
            &mut reopened,
            "subject:1",
            json!({"operation":"write","expected":"2","value":original})
        ),
        committed(5, "3")
    );
    reopened.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn trusted_subject_selection_keeps_records_separate_and_strict_inputs_cannot_spoof_it() {
    let fixture = Fixture::new();
    let mut engine = data_engine(
        StartupAuthorization::Approved,
        false,
        Arc::new(selected_action),
    );
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    for (subject, revision, value) in [
        ("subject:1", "1", "first private draft"),
        ("subject:2", "2", "second private draft"),
    ] {
        assert_eq!(
            dispatch(
                &mut engine,
                subject,
                json!({"operation":"write","expected":null,"value":value})
            ),
            committed(1, revision)
        );
    }
    assert_eq!(
        dispatch(
            &mut engine,
            "subject:1",
            json!({"operation":"read","record":"subject:2"})
        ),
        rejected(2, "synthetic_record_selection_denied")
    );
    let (_, raw) = request(&engine, "subject:1", &json!({"operation":"read"}));
    let mut spoofed = parse_json(&raw).unwrap();
    spoofed["source"] = json!("subject:2");
    assert_eq!(
        engine.dispatch("subject:1", &spoofed.to_string()).err(),
        Some("invalid_input")
    );
    assert_eq!(engine.request_floor("subject:1"), Ok(2));
    assert_eq!(
        engine.dispatch("subject:unknown", &raw).err(),
        Some("invalid_subject")
    );
    let response = match engine.dispatch("subject:1", &raw).unwrap() {
        DispatchResult::Data(result) => serde_json::to_value(result).unwrap(),
        DispatchResult::Event(_) | DispatchResult::Publication(_) | DispatchResult::Upload(_) => {
            panic!("data request was accepted as an event")
        }
    };
    assert_eq!(
        response,
        read_result(3, Some("1"), Some("first private draft"))
    );
    let repeated = match engine.dispatch("subject:1", &raw).unwrap() {
        DispatchResult::Data(result) => serde_json::to_value(result).unwrap(),
        DispatchResult::Event(_) | DispatchResult::Publication(_) | DispatchResult::Upload(_) => {
            panic!("repeated data request entered the event path")
        }
    };
    assert_eq!(repeated, rejected(3, "request_repeated"));
    assert_eq!(
        dispatch(&mut engine, "subject:2", json!({"operation":"read"})),
        read_result(2, Some("2"), Some("second private draft"))
    );
    engine.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn a_connection_closed_during_plugin_evaluation_neither_delivers_data_nor_commits_a_write() {
    let fixture = Fixture::new();
    let active_connection = Arc::new(Mutex::new(None::<Arc<AtomicBool>>));
    let close_during_evaluation = active_connection.clone();
    let evaluation: Arc<DataEvaluation> = Arc::new(move |input| {
        let command = parse_json(input["request"]["value"].as_str().unwrap()).unwrap();
        if command["close"] == true {
            close_during_evaluation
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .store(true, Ordering::Release);
        }
        selected_action(input)
    });
    let mut engine = data_engine(StartupAuthorization::Approved, false, evaluation);
    assert_eq!(
        dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
        rejected(1, "storage_unavailable")
    );
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        engine.write_storage(
            "subject:1",
            None,
            ORIGINAL,
            ekdys_storage::Compression::Disabled
        ),
        Ok(1)
    );
    let retained = fixture.database_hash();
    for command in [
        json!({"operation":"read","close":true}),
        json!({"operation":"read_range","expected":null,"offset":0,"length":8192,"close":true}),
        json!({"operation":"write","expected":"1","value":"must not commit","close":true}),
    ] {
        let connection = Arc::new(AtomicBool::new(false));
        *active_connection.lock().unwrap() = Some(connection.clone());
        let (id, raw) = request(&engine, "subject:1", &command);
        let result = engine.dispatch_connected(
            "subject:1",
            &raw,
            &RequestControl::new(
                &connection,
                Instant::now() + Duration::from_secs(3),
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            ),
        );
        let response = match result.unwrap() {
            DispatchResult::Data(result) => serde_json::to_value(result).unwrap(),
            DispatchResult::Event(_)
            | DispatchResult::Publication(_)
            | DispatchResult::Upload(_) => {
                panic!("closed data call entered the event path")
            }
        };
        assert!(connection.load(Ordering::Acquire));
        assert_eq!(response, rejected(id, "session_closed"));
    }
    assert_eq!(fixture.database_hash(), retained);
    let record = engine.read_storage("subject:1").unwrap().unwrap();
    assert_eq!(record.revision, 1);
    assert!(record.value.as_slice() == ORIGINAL);
    let fresh = AtomicBool::new(false);
    let (id, raw) = request(&engine, "subject:1", &json!({"operation":"read"}));
    let response = match engine
        .dispatch_connected(
            "subject:1",
            &raw,
            &RequestControl::new(
                &fresh,
                Instant::now() + Duration::from_secs(3),
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            ),
        )
        .unwrap()
    {
        DispatchResult::Data(result) => serde_json::to_value(result).unwrap(),
        DispatchResult::Event(_) | DispatchResult::Publication(_) | DispatchResult::Upload(_) => {
            panic!("recovery read entered the event path")
        }
    };
    assert_eq!(
        response,
        read_result(id, Some("1"), Some(std::str::from_utf8(ORIGINAL).unwrap()))
    );
    engine.close_storage().unwrap();
}

#[test]
fn strict_actions_utf8_limits_and_unsupported_stored_values_reject_before_a_legal_recovery() {
    let fixture = Fixture::new();
    let override_output = Arc::new(Mutex::new(None::<String>));
    let selected = override_output.clone();
    let evaluation: Arc<DataEvaluation> = Arc::new(move |input| match &*selected.lock().unwrap() {
        Some(raw) => Ok(raw.clone()),
        None => selected_action(input),
    });
    let mut engine = data_engine(StartupAuthorization::Approved, false, evaluation);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        engine.write_storage(
            "subject:1",
            None,
            ORIGINAL,
            ekdys_storage::Compression::Disabled
        ),
        Ok(1)
    );
    let mut malformed = vec![
        "{}".into(),
        "[]".into(),
        json!({"dataVersion":0,"operation":"read","record":"subject:1"}).to_string(),
        json!({"dataVersion":1,"operation":"delete","record":"subject:1"}).to_string(),
        json!({"dataVersion":1,"operation":"read"}).to_string(),
        json!({"dataVersion":1,"operation":"read","record":"subject:1","expected":null}).to_string(),
        json!({"dataVersion":1,"operation":"write","record":"subject:1","value":"x"}).to_string(),
        json!({"dataVersion":1,"operation":"write","record":"subject:1","expected":1,"value":"x"}).to_string(),
        json!({"dataVersion":1,"operation":"write","record":"subject:1","expected":"1","value":"é".repeat(1025)}).to_string(),
        "{\"dataVersion\":1,\"operation\":\"read\",\"record\":\"subject:1\",\"record\":\"subject:2\"}".into(),
        r#"{"dataVersion":1,"operation":"write","record":"subject:1","expected":null,"value":"first","v\u0061lue":"second"}"#.into(),
        r#"{"dataVersion":1,"operation":"write","record":"subject:1","expected":null,"value":"must clear","unknown":true}"#.into(),
        r#"{"dataVersion":1,"operation":"write","record":"subject:1","value":"must clear"}"#.into(),
        r#"{"dataVersion":1,"operation":"write","record":"subject:1","expected":null,"value":"\ud800"}"#.into(),
        r#"{"dataVersion":1,"operation":"read","record":"subject:1"} true"#.into(),
    ];
    for field in ["value", "offset", "length", "totalBytes"] {
        let mut bad = json!({"dataVersion":1,"operation":"read","record":"subject:1"});
        bad[field] = Value::Null;
        malformed.push(bad.to_string());
    }
    for value in [json!({"nested":1}), json!([1]), json!(true), Value::Null] {
        malformed.push(json!({"dataVersion":1,"operation":"write","record":"subject:1","expected":null,"value":value}).to_string());
    }
    malformed.push(format!(
        "{}{}",
        " ".repeat(16_384),
        r#"{"dataVersion":1,"operation":"read","record":"subject:1"}"#
    ));
    for expected in ["0", "01", "+1", "1.0", "1e3", "9223372036854775808"] {
        malformed.push(json!({"dataVersion":1,"operation":"write","record":"subject:1","expected":expected,"value":"x"}).to_string());
        malformed.push(json!({"dataVersion":1,"operation":"read_range","record":"subject:1","expected":expected,"offset":0,"length":8192}).to_string());
    }
    let range = json!({"dataVersion":1,"operation":"read_range","record":"subject:1","expected":null,"offset":0,"length":8192});
    for (field, value) in [
        ("offset", json!(1)),
        ("offset", json!(-1)),
        ("offset", json!(65537)),
        ("offset", json!(0.5)),
        ("offset", json!(u64::MAX)),
        ("length", json!(0)),
        ("length", json!(8193)),
        ("length", json!(true)),
        ("length", json!(1.5)),
        ("expected", json!(1)),
    ] {
        let mut bad = range.clone();
        bad[field] = value;
        malformed.push(bad.to_string());
    }
    for missing in ["expected", "offset", "length"] {
        let mut bad = range.clone();
        bad.as_object_mut().unwrap().remove(missing);
        malformed.push(bad.to_string());
    }
    let mut extra = range.clone();
    extra["value"] = json!("unrequested data");
    malformed.push(extra.to_string());
    for record in [
        String::new(),
        "x".repeat(65),
        "Subject:1".into(),
        "path/record".into(),
    ] {
        malformed.push(json!({"dataVersion":1,"operation":"read","record":record}).to_string());
    }
    for raw in malformed {
        *override_output.lock().unwrap() = Some(raw);
        let id = engine.request_floor("subject:1").unwrap() + 1;
        assert_eq!(
            dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
            rejected(id, "invalid_storage_action")
        );
    }
    *override_output.lock().unwrap() = Some(json!({"dataVersion":1,"operation":"write","record":"subject:1","expected":"9223372036854775807","value":"x"}).to_string());
    let id = engine.request_floor("subject:1").unwrap() + 1;
    assert_eq!(
        dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
        rejected(id, "storage_revision_conflict")
    );
    *override_output.lock().unwrap() =
        Some(json!({"dataVersion":1,"operation":"read","record":"a".repeat(64)}).to_string());
    let id = engine.request_floor("subject:1").unwrap() + 1;
    assert_eq!(
        dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
        read_result(id, None, None)
    );
    let boundary = "é".repeat(1024);
    *override_output.lock().unwrap() = Some(json!({"dataVersion":1,"operation":"write","record":"subject:1","expected":"1","value":boundary.as_str()}).to_string());
    let id = engine.request_floor("subject:1").unwrap() + 1;
    assert_eq!(
        dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
        committed(id, "2")
    );
    *override_output.lock().unwrap() = None;
    let id = engine.request_floor("subject:1").unwrap() + 1;
    assert_eq!(
        dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
        read_result(id, Some("2"), Some(&boundary))
    );
    let mut revision = 2;
    for value in [vec![0xff], vec![b'x'; 2049]] {
        revision += 1;
        assert_eq!(
            engine.write_storage(
                "subject:1",
                Some(revision - 1),
                &value,
                ekdys_storage::Compression::Disabled
            ),
            Ok(revision)
        );
        let id = engine.request_floor("subject:1").unwrap() + 1;
        assert_eq!(
            dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
            rejected(id, "storage_value_unsupported")
        );
        let result = dispatch(
            &mut engine,
            "subject:1",
            json!({"operation":"read_range","expected":null,"offset":0,"length":8192}),
        );
        assert_eq!(result["status"], "range");
        assert_eq!(result["revision"], revision.to_string());
        assert_eq!(result["totalBytes"], value.len());
        assert_eq!(
            data_encoding::BASE64
                .decode(result["value"].as_str().unwrap().as_bytes())
                .unwrap(),
            value
        );
    }
    assert_eq!(
        engine.write_storage(
            "subject:1",
            Some(revision),
            b"",
            ekdys_storage::Compression::Disabled
        ),
        Ok(revision + 1)
    );
    let id = engine.request_floor("subject:1").unwrap() + 1;
    let final_revision = (revision + 1).to_string();
    assert_eq!(
        dispatch(&mut engine, "subject:1", json!({"operation":"read"})),
        read_result(id, Some(&final_revision), Some(""))
    );
    engine.close_storage().unwrap();
    fixture.assert_encrypted();
}
