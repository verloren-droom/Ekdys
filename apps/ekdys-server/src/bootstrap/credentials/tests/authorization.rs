use super::*;
use crate::{authorization::policy::AuthorizationPolicy, test_support};
use ekdys_core::Capability;
use serde_json::{Value, json};

fn deployment() -> (Value, ekdys_package::Package) {
    let package = test_support::package(
        include_str!("../../../../../../tests/fixtures/plugins/chat-ts/plugin.json"),
        include_str!("../../../../../../tests/fixtures/plugins/chat-ts/plugin.js"),
    );
    let document = json!([{
        "id":package.manifest().name,
        "packageHash":encode_hex(package.sha256()),
        "capabilities":[Capability::AppHandle],
    }]);
    (document, package)
}

#[test]
fn signed_payload_requires_unambiguous_policy_before_independent_owner_transfer() {
    let (policy, package) = deployment();
    let mut baseline: Value = serde_json::from_str(&configuration([
        ("subject:1", HASHES[0]),
        ("subject:2", HASHES[1]),
    ]))
    .unwrap();
    baseline["authorization"] = policy.clone();
    let payload = baseline.to_string();
    let (raw, trust) = signed_payload(&TEST_SEED, &payload);
    let (credentials, administrator, policy) = BootstrapConfiguration::from_json(&raw, &trust)
        .unwrap()
        .into_parts();
    assert_eq!(credentials.subject_ids(), ["subject:1", "subject:2"]);
    assert_eq!(
        policy.allowed_capabilities(&package),
        Ok(&[Capability::AppHandle][..])
    );

    let mut missing = baseline.clone();
    missing.as_object_mut().unwrap().remove("authorization");
    let (old_schema, old_trust) =
        signed_unchecked_payload(&TEST_SEED, &missing.to_string(), BOOTSTRAP_DOMAIN);
    assert_eq!(
        BootstrapConfiguration::from_json(&old_schema, &old_trust).err(),
        Some("invalid_credentials")
    );
    assert_eq!(
        sign_bootstrap(&TEST_SEED, &missing.to_string()).err(),
        Some("invalid_credentials")
    );
    for value in [
        Value::Null,
        json!({}),
        json!([{"id":"dev.ekdys.chat","packageHash":"a".repeat(64)}]),
    ] {
        let mut invalid = baseline.clone();
        invalid["authorization"] = value;
        let (raw, trust) =
            signed_unchecked_payload(&TEST_SEED, &invalid.to_string(), BOOTSTRAP_DOMAIN);
        assert_eq!(
            BootstrapConfiguration::from_json(&raw, &trust).err(),
            Some("invalid_authorization_policy")
        );
    }
    let duplicate_policy = format!(
        "{{\"administrator\":{},\"subjects\":{},\"authorizationState\":null,\"authorization\":[],\"authorization\":[]}}",
        baseline["administrator"], baseline["subjects"]
    );
    let duplicate_capabilities = format!(
        "{{\"administrator\":{},\"subjects\":{},\"authorizationState\":null,\"authorization\":[{{\"id\":\"dev.ekdys.chat\",\"packageHash\":\"{}\",\"capabilities\":[],\"capabilities\":[]}}]}}",
        baseline["administrator"],
        baseline["subjects"],
        encode_hex(package.sha256())
    );
    for document in [duplicate_policy, duplicate_capabilities] {
        let (raw, trust) = signed_unchecked_payload(&TEST_SEED, &document, BOOTSTRAP_DOMAIN);
        assert_eq!(
            BootstrapConfiguration::from_json(&raw, &trust).err(),
            Some("invalid_credentials")
        );
    }
    let update = BootstrapConfiguration::from_json(&raw, &trust)
        .unwrap()
        .into_authorization_update(&administrator, &credentials.subject_ids())
        .unwrap();
    assert_eq!(update, policy);
}

#[test]
fn authorization_update_keeps_administrator_and_stable_subjects_without_changing_credentials() {
    let (policy, package) = deployment();
    let mut baseline: Value = serde_json::from_str(&configuration([
        ("subject:1", HASHES[0]),
        ("subject:2", HASHES[1]),
    ]))
    .unwrap();
    baseline["authorization"] = policy;
    let (raw, trust) = signed_payload(&TEST_SEED, &baseline.to_string());
    let (credentials, administrator, _) = BootstrapConfiguration::from_json(&raw, &trust)
        .unwrap()
        .into_parts();
    baseline["subjects"].as_array_mut().unwrap().reverse();
    baseline["subjects"][0]["credentialHash"] = Value::Null;
    baseline["authorization"][0]["capabilities"] = json!([]);
    let (raw, trust) = signed_payload(&TEST_SEED, &baseline.to_string());
    let update = BootstrapConfiguration::from_json(&raw, &trust)
        .unwrap()
        .into_authorization_update(&administrator, &credentials.subject_ids())
        .unwrap();
    assert_eq!(update.allowed_capabilities(&package), Ok(&[][..]));
    assert_eq!(credentials.subject_index(&"1".repeat(64)), Some(0));
    assert_eq!(credentials.subject_index(&"2".repeat(64)), Some(1));

    for (field, value, error) in [
        (
            "administrator",
            json!({"id":"administrator:other","publicKey":baseline["administrator"]["publicKey"]}),
            "credential_administrator_changed",
        ),
        (
            "subjects",
            json!([{"id":"subject:other","credentialHash":HASHES[0]}, {"id":"subject:1","credentialHash":HASHES[1]}]),
            "credential_subjects_changed",
        ),
    ] {
        let mut invalid = baseline.clone();
        invalid[field] = value;
        let (raw, trust) = signed_payload(&TEST_SEED, &invalid.to_string());
        assert_eq!(
            BootstrapConfiguration::from_json(&raw, &trust)
                .unwrap()
                .into_authorization_update(&administrator, &credentials.subject_ids()),
            Err(error)
        );
    }
    let valid = AuthorizationPolicy::from_value(json!([])).unwrap();
    assert_eq!(valid.allowed_capabilities(&package), Ok(&[][..]));
}

#[test]
fn authorization_updates_require_the_complete_roster_in_any_order() {
    let payload = configuration([
        ("subject:a", HASHES[0]),
        ("subject:b", HASHES[1]),
        ("subject:c", &encode_hex(&credential_hash(&"3".repeat(64)))),
    ]);
    let (raw, trust) = signed_payload(&TEST_SEED, &payload);
    let load = || BootstrapConfiguration::from_json(&raw, &trust).unwrap();
    let (_, administrator, policy) = load().into_parts();
    let update = |ids: &[&str]| {
        let current = ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        load().into_authorization_update(&administrator, &current)
    };
    assert_eq!(update(&["subject:c", "subject:a", "subject:b"]), Ok(policy));
    for invalid in [
        &["subject:a", "subject:b"][..],
        &["subject:a", "subject:b", "subject:c", "subject:d"],
        &["subject:a", "subject:b", "subject:a"],
        &["subject:a", "subject:b", "subject:d"],
    ] {
        assert_eq!(update(invalid), Err("credential_subjects_changed"));
    }
}
