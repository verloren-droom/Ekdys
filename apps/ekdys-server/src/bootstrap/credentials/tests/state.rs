use super::*;
use serde_json::json;

fn load(value: &serde_json::Value) -> Result<BootstrapConfiguration, &'static str> {
    let (raw, trust) = signed_unchecked_payload(&TEST_SEED, &value.to_string(), BOOTSTRAP_DOMAIN);
    BootstrapConfiguration::from_json(&raw, &trust)
}

#[test]
fn authorization_state_requires_an_explicit_volatile_or_exact_persistent_target() {
    let value: serde_json::Value = serde_json::from_str(&configuration([
        ("subject:alice", HASHES[0]),
        ("subject:bob", HASHES[1]),
    ]))
    .unwrap();
    assert!(
        load(&value)
            .unwrap()
            .authorization_state_binding()
            .is_none()
    );
    let mut missing = value.clone();
    missing
        .as_object_mut()
        .unwrap()
        .remove("authorizationState");
    assert_eq!(load(&missing).err(), Some("invalid_credentials"));
    for invalid in [json!(false), json!(0), json!({}), json!([])] {
        let mut candidate = value.clone();
        candidate["authorizationState"] = invalid;
        assert_eq!(load(&candidate).err(), Some("invalid_credentials"));
    }
    for invalid in [
        json!(""),
        json!("1".repeat(31)),
        json!("1".repeat(33)),
        json!("A".repeat(32)),
        json!("g".repeat(32)),
        json!("0".repeat(32)),
    ] {
        let mut candidate = value.clone();
        candidate["authorizationState"] = invalid;
        assert_eq!(
            load(&candidate).err(),
            Some("invalid_authorization_state_id")
        );
    }
    let mut persistent = value;
    persistent["authorizationState"] = json!("1".repeat(32));
    assert!(
        load(&persistent)
            .unwrap()
            .authorization_state_binding()
            .is_some()
    );
}

#[test]
fn persistent_state_binding_survives_credential_restriction_but_not_target_or_identity_replacement()
{
    let mut value: serde_json::Value = serde_json::from_str(&configuration([
        ("subject:alice", HASHES[0]),
        ("subject:bob", HASHES[1]),
        (
            "subject:carol",
            &encode_hex(&credential_hash(&"3".repeat(64))),
        ),
    ]))
    .unwrap();
    value["authorizationState"] = json!("2".repeat(32));
    let original = load(&value).unwrap().authorization_state_binding().unwrap();
    value["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    value["subjects"][2]["credentialHash"] = serde_json::Value::Null;
    assert_eq!(
        load(&value).unwrap().authorization_state_binding().unwrap(),
        original
    );
    value["subjects"].as_array_mut().unwrap().reverse();
    assert_eq!(
        load(&value).unwrap().authorization_state_binding().unwrap(),
        original
    );
    for field in [
        "authorizationState",
        "subject",
        "missing_subject",
        "administrator",
    ] {
        let mut candidate = value.clone();
        match field {
            "authorizationState" => candidate[field] = json!("3".repeat(32)),
            "subject" => candidate["subjects"][0]["id"] = json!("subject:other"),
            "missing_subject" => {
                candidate["subjects"].as_array_mut().unwrap().pop();
            }
            _ => candidate["administrator"]["id"] = json!("administrator:other"),
        }
        assert_ne!(
            load(&candidate)
                .unwrap()
                .authorization_state_binding()
                .unwrap(),
            original
        );
    }
}
