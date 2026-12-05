use super::*;

const CONSUMER: &str = "dev.test.reader";
const API_SCOPE: &str = "api:dev.test.application/document/1/title";
const ACCOUNT: &str = "user:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn plugin_api_rejects_writes_extra_fields_and_late_account_revocation() {
    let app = storage_application();
    let mut manifest = serde_json::to_value(app.manifest()).unwrap();
    manifest["contributions"] = json!([{"type":"api.export","api":"document","version":1,
        "operation":"title","input":[{"name":"id","maxBytes":32}],
        "output":[{"name":"title","maxBytes":32}]}]);
    let app = admitted_package(&manifest.to_string(), app.source());
    let consumer = admitted_package(
        &json!({"formatVersion":1,"id":CONSUMER,"version":"0.1.1","publisher":"dev.test",
            "apiVersion":1,"target":"server","entry":"plugin.js",
            "permissions":[{"capability":"host.app.invoke","scope":API_SCOPE,
                "purpose":"Read the selected document title","required":true}],
            "dependencies":[{"id":APPLICATION,"version":"0.1.1","required":true}]})
        .to_string(),
        "consumer",
    );
    let mode = Arc::new(AtomicUsize::new(0));
    let revoked = Arc::new(AtomicBool::new(false));
    let observed = Arc::new(AtomicUsize::new(0));
    let evaluation: Arc<Evaluation> = {
        let mode = Arc::clone(&mode);
        let revoked = Arc::clone(&revoked);
        let observed = Arc::clone(&observed);
        Arc::new(move |source, raw, _, _| {
            let input = parse_json(raw).unwrap();
            let mode = mode.load(Ordering::Relaxed);
            if source.source == "consumer" {
                if let Some(result) = input.get("result") {
                    observed.fetch_add(1, Ordering::Relaxed);
                    if mode == 3 {
                        revoked.store(true, Ordering::Release);
                    }
                    return Ok(json!({"value":result}).to_string());
                }
                return Ok(if mode == 4 {
                    json!({"apiRequest":true,"input":{"id":"unselected"}})
                } else {
                    json!({"apiRequest":true})
                }
                .to_string());
            }
            if input["eventVersion"] == 1 {
                return Ok(application_output(raw));
            }
            assert_eq!(
                input["request"]["source"],
                "subject:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            );
            assert_eq!(input["request"]["action"], "plugin-api");
            if input.get("record").is_none() {
                return Ok(
                    json!({"dataVersion":1,"operation":"transform","record":RECORD}).to_string(),
                );
            }
            let response = if mode == 2 {
                json!({"title":"Synthetic title","extra":"Private field"})
            } else {
                json!({"title":"Synthetic title"})
            };
            Ok(
                json!({"dataVersion":1,"value":(mode == 1).then_some("forbidden write"),
                "response":response.to_string()})
                .to_string(),
            )
        })
    };
    let fixture = Fixture::new();
    let mut engine = crate::test_support::engine(
        app,
        Some(consumer),
        Duration::from_secs(60),
        evaluation,
        crate::test_support::subject_ids(),
    )
    .unwrap();
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        engine.approve_application(capability).unwrap();
    }
    engine.control("start extension").unwrap();
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    engine
        .write_storage(RECORD, None, ORIGINAL, ekdys_storage::Compression::Disabled)
        .unwrap();

    let active = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(30);
    let current = || {
        if revoked.load(Ordering::Acquire) {
            Err("session_closed")
        } else {
            Ok(())
        }
    };
    let request = format!(
        "api {}",
        json!({"consumer":CONSUMER,"scope":API_SCOPE,"input":{"id":"selected"}})
    );
    let call = |engine: &mut Engine| {
        let control = RequestControl::new(
            &active,
            deadline,
            &active,
            Instant::now() + Duration::from_secs(1),
        )
        .with_commit(&current);
        let result = engine
            .dispatch_authenticated_account_input(
                ACCOUNT,
                APPLICATION,
                "append",
                &request,
                &control,
            )
            .unwrap();
        serde_json::to_value(result).unwrap()
    };
    for (case, expected) in [
        (1, "invalid_storage_action"),
        (2, "invalid_plugin_api_output"),
        (4, "invalid_plugin_api_output"),
    ] {
        mode.store(case, Ordering::Relaxed);
        let result = call(&mut engine);
        assert_eq!(result["code"], expected, "{result}");
        assert!(result.get("value").is_none());
    }
    assert_eq!(observed.load(Ordering::Relaxed), 0);
    assert_eq!(
        engine
            .read_storage(RECORD)
            .unwrap()
            .unwrap()
            .value
            .as_slice(),
        ORIGINAL
    );
    mode.store(3, Ordering::Relaxed);
    let result = call(&mut engine);
    assert_eq!(result["code"], "session_closed");
    assert!(result.get("value").is_none());
    assert_eq!(observed.load(Ordering::Relaxed), 1);
    revoked.store(false, Ordering::Release);
    mode.store(0, Ordering::Relaxed);
    let result = call(&mut engine);
    assert_eq!(result["status"], "read");
    assert_eq!(result["revision"], Value::Null);
    assert_eq!(
        parse_json(result["value"].as_str().unwrap()).unwrap(),
        json!({"title":"Synthetic title"})
    );
    engine.close_storage().unwrap();
}
