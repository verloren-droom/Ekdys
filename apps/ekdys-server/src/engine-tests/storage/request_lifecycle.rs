//! Noncooperative application output cannot bypass the request's final stop check.
use super::*;
use crate::engine::{DispatchResult, REQUEST_TIMEOUT, RequestControl};

fn outcome(result: DispatchResult) -> Value {
    match result {
        DispatchResult::Data(result) => serde_json::to_value(result).unwrap(),
        DispatchResult::Publication(result) => serde_json::to_value(result).unwrap(),
        DispatchResult::Event(_) | DispatchResult::Upload(_) => {
            panic!("storage work committed the memory view")
        }
    }
}

fn request(engine: &Engine, kind: &str, key: &str, expected: u64) -> String {
    let id = engine.request_floor("subject:1").unwrap() + 1;
    let mut raw = json!({"version":1,"kind":kind,"id":id,"revision":engine.revision(),
        "inputRevision":engine.input_revision(),"action":"append","value":expected.to_string()});
    if kind == "event" {
        raw["operation"] = json!("publish");
        raw["key"] = json!(key);
    }
    raw.to_string()
}

#[test]
fn stopped_record_and_event_tasks_preserve_encrypted_content_then_fresh_requests_recover() {
    for kind in ["data", "event"] {
        let fixture = Fixture::new();
        let closed = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::new(AtomicBool::new(false));
        let mode = Arc::new(AtomicUsize::new(0));
        let calls = Arc::new(AtomicUsize::new(0));
        let (close_during, stop_during, selected_mode, counted) = (
            closed.clone(),
            shutdown.clone(),
            mode.clone(),
            calls.clone(),
        );
        let evaluate: Arc<Evaluation> = Arc::new(move |_, raw, cancellation, _| {
            let input = parse_json(raw).unwrap();
            if input["dataVersion"] != 1 && input["publishVersion"] != 1 {
                return Ok(application_output(raw));
            }
            counted.fetch_add(1, Ordering::SeqCst);
            match selected_mode.swap(0, Ordering::SeqCst) {
                1 => close_during.store(true, Ordering::Release),
                2 => stop_during.store(true, Ordering::Release),
                3 => {
                    let limit = Instant::now() + Duration::from_secs(2);
                    while !cancellation.is_cancelled() {
                        assert!(Instant::now() < limit, "request deadline was not observed");
                        thread::yield_now();
                    }
                }
                0 => {}
                _ => unreachable!(),
            }
            // Deliberately ignore cancellation and return a valid declaration.
            // Engine must protect the Store even if this trusted adapter misbehaves.
            Ok(if input["dataVersion"] == 1 {
                json!({"dataVersion":1,"operation":"write","record":"subject:1",
                    "expected":input["request"]["value"],
                    "value":std::str::from_utf8(UPDATED).unwrap()})
                .to_string()
            } else {
                json!({"publishVersion":1,"topic":"updated","payload":"bounded persistent event"})
                    .to_string()
            })
        });
        let app = storage_application();
        let policy = crate::test_support::authorization_policy(&app, None);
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
        assert_eq!(
            engine.write_storage(
                "subject:1",
                None,
                ORIGINAL,
                ekdys_storage::Compression::Disabled
            ),
            Ok(1)
        );
        let retained = (
            engine.state.clone(),
            engine.view.clone(),
            engine.revision(),
            engine.input_revision(),
        );
        let expires = Instant::now() + Duration::from_secs(60);
        let mut record_revision = 1;
        for (reason, code) in [
            (1, "session_closed"),
            (2, "server_stopping"),
            (3, "request_expired"),
        ] {
            let key = format!("{reason:032x}");
            let before = fixture.database_hash();
            mode.store(reason, Ordering::SeqCst);
            let raw = request(&engine, kind, &key, record_revision);
            let deadline = Instant::now()
                + if reason == 3 {
                    Duration::from_millis(5)
                } else {
                    REQUEST_TIMEOUT
                };
            let result = engine
                .dispatch_connected(
                    "subject:1",
                    &raw,
                    &RequestControl::new(&closed, expires, &shutdown, deadline),
                )
                .unwrap();
            assert_eq!(outcome(result)["code"], code);
            assert_eq!(
                fixture.database_hash(),
                before,
                "stopped work changed encrypted files"
            );
            closed.store(false, Ordering::Release);
            shutdown.store(false, Ordering::Release);
            let record = engine.read_storage("subject:1").unwrap().unwrap();
            assert_eq!(record.revision, record_revision);
            assert_eq!(
                &*record.value,
                if record_revision == 1 {
                    ORIGINAL
                } else {
                    UPDATED
                }
            );
            if kind == "event" {
                let lookup = json!({"version":1,"kind":"event","operation":"lookup","key":key,
                    "id":engine.request_floor("subject:1").unwrap()+1})
                .to_string();
                assert_eq!(
                    outcome(engine.dispatch("subject:1", &lookup).unwrap())["status"],
                    "missing"
                );
            }
            let raw = request(&engine, kind, &key, record_revision);
            let control = RequestControl::new(
                &closed,
                expires,
                &shutdown,
                Instant::now() + REQUEST_TIMEOUT,
            );
            assert_eq!(
                outcome(
                    engine
                        .dispatch_connected("subject:1", &raw, &control)
                        .unwrap()
                )["status"],
                "committed"
            );
            if kind == "data" {
                record_revision += 1;
            } else {
                let raw = request(&engine, kind, &key, record_revision);
                assert_eq!(
                    outcome(
                        engine
                            .dispatch_connected("subject:1", &raw, &control)
                            .unwrap()
                    )["duplicate"],
                    true
                );
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 6);
        assert_eq!(
            retained,
            (
                engine.state.clone(),
                engine.view.clone(),
                engine.revision(),
                engine.input_revision()
            )
        );
        assert_eq!(engine.queue.len(), 0);
        assert!(engine.inflight.is_none());
        engine.close_storage().unwrap();
        drop(engine);
        let mut fresh = storage_engine(StartupAuthorization::Approved, false);
        fresh
            .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
            .unwrap();
        let recovered = fresh.read_storage("subject:1").unwrap().unwrap();
        assert_eq!(recovered.revision, record_revision);
        assert_eq!(
            &*recovered.value,
            if kind == "data" { UPDATED } else { ORIGINAL }
        );
        fresh.close_storage().unwrap();
        drop(fresh);
        fixture.assert_encrypted();
    }
}
