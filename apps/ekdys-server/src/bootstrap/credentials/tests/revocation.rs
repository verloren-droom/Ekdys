use super::*;

#[test]
fn signed_revocation_survives_reloading_and_only_fresh_explicit_configuration_restores_access() {
    use crate::authorization::control::{ControlChallenge, sign_control};

    let active_payload = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let (active_raw, active_trust) = signed_payload(&TEST_SEED, &active_payload);
    let active = load_credentials(&active_raw, &active_trust).unwrap();
    assert_eq!(active.subject_index(&"1".repeat(64)), Some(0));
    assert_eq!(active.subject_index(&"2".repeat(64)), Some(1));

    let mut revoked: serde_json::Value = serde_json::from_str(&active_payload).unwrap();
    revoked["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let revoked_payload = revoked.to_string();
    assert!(!revoked_payload.contains(HASHES[0]));
    let (revoked_raw, revoked_trust) = signed_payload(&TEST_SEED, &revoked_payload);
    assert_eq!(
        BootstrapConfiguration::from_json(&active_raw, &revoked_trust).err(),
        Some("bootstrap_configuration_mismatch")
    );

    for _ in 0..2 {
        let (mut credentials, administrator, _) =
            BootstrapConfiguration::from_json(&revoked_raw, &revoked_trust)
                .unwrap()
                .into_parts();
        assert_eq!(credentials.subject_ids(), active.subject_ids());
        assert_eq!(credentials.index_for_id("subject:1"), Some(0));
        assert_eq!(credentials.subject_index(&"1".repeat(64)), None);
        assert_eq!(credentials.subject_index(&"2".repeat(64)), Some(1));
        credentials.revoke(0);
        credentials.revoke(0);
        assert_eq!(credentials.index_for_id("subject:1"), Some(0));
        assert_eq!(credentials.subject_index(&"2".repeat(64)), Some(1));
        let challenge = ControlChallenge::new(administrator).unwrap();
        let proof = sign_control(&[9; 32], &challenge.request_json()).unwrap();
        assert_eq!(challenge.verify(&proof.signature).map(|_| ()), Ok(()));
    }

    revoked["subjects"][0]["credentialHash"] =
        serde_json::json!(encode_hex(&credential_hash(&"3".repeat(64))));
    let restored_payload = revoked.to_string();
    let (restored_raw, restored_trust) = signed_payload(&TEST_SEED, &restored_payload);
    assert_eq!(
        BootstrapConfiguration::from_json(&restored_raw, &revoked_trust).err(),
        Some("bootstrap_configuration_mismatch")
    );
    assert_eq!(
        BootstrapConfiguration::from_json(&revoked_raw, &restored_trust).err(),
        Some("bootstrap_configuration_mismatch")
    );
    let restored = load_credentials(&restored_raw, &restored_trust).unwrap();
    assert_eq!(restored.subject_ids(), active.subject_ids());
    assert_eq!(restored.subject_index(&"1".repeat(64)), None);
    assert_eq!(restored.subject_index(&"3".repeat(64)), Some(0));
    assert_eq!(restored.subject_index(&"2".repeat(64)), Some(1));
    let still_revoked = load_credentials(&revoked_raw, &revoked_trust).unwrap();
    assert_eq!(still_revoked.subject_index(&"1".repeat(64)), None);
    assert_eq!(still_revoked.subject_index(&"3".repeat(64)), None);
    assert_eq!(still_revoked.subject_index(&"2".repeat(64)), Some(1));
    // New configuration does not hot-revoke a previously loaded owner.
    assert_eq!(active.subject_index(&"1".repeat(64)), Some(0));
}

#[test]
fn all_revoked_business_credentials_keep_control_authentication_and_stable_management_targets() {
    use crate::authorization::control::{ControlChallenge, sign_control};

    let mut document: serde_json::Value = serde_json::from_str(&configuration([
        ("subject:1", HASHES[0]),
        ("subject:2", HASHES[1]),
    ]))
    .unwrap();
    for subject in document["subjects"].as_array_mut().unwrap() {
        subject["credentialHash"] = serde_json::Value::Null;
    }
    let payload = document.to_string();
    let (raw, trust) = signed_payload(&TEST_SEED, &payload);
    for _ in 0..2 {
        let (mut credentials, administrator, _) = BootstrapConfiguration::from_json(&raw, &trust)
            .unwrap()
            .into_parts();
        assert_eq!(credentials.subject_ids(), ["subject:1", "subject:2"]);
        for (index, subject) in ["subject:1", "subject:2"].into_iter().enumerate() {
            assert_eq!(credentials.index_for_id(subject), Some(index));
            credentials.revoke(index);
            credentials.revoke(index);
            assert_eq!(credentials.index_for_id(subject), Some(index));
        }
        for token in ["1".repeat(64), "2".repeat(64), "3".repeat(64)] {
            assert_eq!(credentials.subject_index(&token), None);
        }
        let challenge = ControlChallenge::new(administrator).unwrap();
        let proof = sign_control(&[9; 32], &challenge.request_json()).unwrap();
        assert_eq!(challenge.verify(&proof.signature).map(|_| ()), Ok(()));
    }

    document["subjects"][0]["credentialHash"] =
        serde_json::json!(encode_hex(&credential_hash(&"3".repeat(64))));
    let (restored_raw, restored_trust) = signed_payload(&TEST_SEED, &document.to_string());
    let restored = load_credentials(&restored_raw, &restored_trust).unwrap();
    assert_eq!(restored.subject_index(&"3".repeat(64)), Some(0));
    assert_eq!(restored.subject_index(&"1".repeat(64)), None);
    assert_eq!(restored.subject_index(&"2".repeat(64)), None);
    assert_eq!(restored.index_for_id("subject:2"), Some(1));
}

#[test]
fn revocation_requires_explicit_null_and_rejects_missing_or_ambiguous_state_before_recovery() {
    let active = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let mut baseline: serde_json::Value = serde_json::from_str(&active).unwrap();
    baseline["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let current = credentials_from_payload(&baseline.to_string()).unwrap();
    let mut invalid = Vec::new();
    for index in 0..SUBJECT_COUNT {
        let mut missing = baseline.clone();
        missing["subjects"][index]
            .as_object_mut()
            .unwrap()
            .remove("credentialHash");
        invalid.push(missing.to_string());
        for value in [
            serde_json::json!(false),
            serde_json::json!(true),
            serde_json::json!(0),
            serde_json::json!([]),
            serde_json::json!({}),
            serde_json::json!("null"),
        ] {
            let mut changed = baseline.clone();
            changed["subjects"][index]["credentialHash"] = value;
            invalid.push(changed.to_string());
        }
    }
    let mut extra = baseline.clone();
    extra["subjects"][0]["disabled"] = serde_json::json!(true);
    invalid.push(extra.to_string());
    let mut duplicate_active = baseline.clone();
    duplicate_active["subjects"][0]["credentialHash"] = serde_json::json!(HASHES[1]);
    invalid.push(duplicate_active.to_string());
    let mut duplicate_revoked_id = baseline.clone();
    duplicate_revoked_id["subjects"][1] = baseline["subjects"][0].clone();
    invalid.push(duplicate_revoked_id.to_string());
    let administrator = &baseline["administrator"];
    let second = &baseline["subjects"][1];
    invalid.push(format!(
        "{{\"authorizationState\":null,\"authorization\":[],\"administrator\":{administrator},\"subjects\":[{{\"id\":\"subject:1\",\"credentialHash\":null,\"credentialHash\":null}},{second}]}}"
    ));
    invalid.push(format!(
        "{{\"authorizationState\":null,\"authorization\":[],\"administrator\":{administrator},\"subjects\":[{{\"id\":\"subject:1\",\"credentialHash\":null,\"credentialHash\":\"{}\"}},{second}]}}", HASHES[0]
    ));
    for payload in invalid {
        assert_eq!(
            sign_bootstrap(&TEST_SEED, &payload).err(),
            Some("invalid_credentials")
        );
        let (raw, trust) = signed_unchecked_payload(&TEST_SEED, &payload, BOOTSTRAP_DOMAIN);
        assert_eq!(
            BootstrapConfiguration::from_json(&raw, &trust).err(),
            Some("invalid_credentials")
        );
        assert_eq!(current.subject_index(&"1".repeat(64)), None);
        assert_eq!(current.subject_index(&"2".repeat(64)), Some(1));
    }
    let recovered = credentials_from_payload(&baseline.to_string()).unwrap();
    assert_eq!(recovered.subject_ids(), current.subject_ids());
    assert_eq!(recovered.subject_index(&"1".repeat(64)), None);
    assert_eq!(recovered.subject_index(&"2".repeat(64)), Some(1));
}
