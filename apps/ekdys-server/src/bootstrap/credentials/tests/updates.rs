use super::*;
use crate::authorization::control::{ControlChallenge, sign_control};

#[test]
fn authenticated_administrator_applies_reordered_revocation_without_accepting_reactivation() {
    let active_payload = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let (active_raw, trust) = signed_payload(&TEST_SEED, &active_payload);
    let (mut current, administrator, _) = BootstrapConfiguration::from_json(&active_raw, &trust)
        .unwrap()
        .into_parts();
    let challenge = ControlChallenge::new(administrator).unwrap();
    let proof = sign_control(&[9; 32], &challenge.request_json()).unwrap();
    // Authentication transfers the existing identity to its control owner.
    let authenticated = challenge.verify(&proof.signature).unwrap();

    let mut revoked: serde_json::Value = serde_json::from_str(&active_payload).unwrap();
    revoked["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    revoked["subjects"].as_array_mut().unwrap().reverse();
    let payload = revoked.to_string();
    let (raw, _) = signed_payload(&TEST_SEED, &payload);
    let expected = trust
        .for_configuration(&configuration_hash(&payload))
        .unwrap();
    assert_eq!(
        BootstrapConfiguration::from_json(&raw, &trust).err(),
        Some("bootstrap_configuration_mismatch")
    );
    for _ in 0..2 {
        let update = BootstrapConfiguration::from_json(&raw, &expected)
            .unwrap()
            .into_credential_update(&authenticated)
            .unwrap();
        assert_eq!(current.apply_restrictions(update), Ok(vec![true, false]));
        assert_eq!(current.subject_ids(), ["subject:1", "subject:2"]);
        assert_eq!(current.subject_index(&"1".repeat(64)), None);
        assert_eq!(current.subject_index(&"2".repeat(64)), Some(1));
    }

    let replay = BootstrapConfiguration::from_json(&active_raw, &trust)
        .unwrap()
        .into_credential_update(&authenticated)
        .unwrap();
    assert_eq!(
        current.apply_restrictions(replay),
        Err("credential_update_not_restrictive")
    );
    assert_eq!(current.subject_index(&"1".repeat(64)), None);
    assert_eq!(current.subject_index(&"2".repeat(64)), Some(1));

    revoked["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let payload = revoked.to_string();
    let (raw, _) = signed_payload(&TEST_SEED, &payload);
    let expected = trust
        .for_configuration(&configuration_hash(&payload))
        .unwrap();
    let update = BootstrapConfiguration::from_json(&raw, &expected)
        .unwrap()
        .into_credential_update(&authenticated)
        .unwrap();
    assert_eq!(current.apply_restrictions(update), Ok(vec![true, true]));
    assert_eq!(current.subject_index(&"2".repeat(64)), None);
}

#[test]
fn online_policy_keeps_the_original_root_and_administrator_before_valid_recovery() {
    let payload = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let (raw, trust) = signed_payload(&TEST_SEED, &payload);
    let (mut current, administrator, _) = BootstrapConfiguration::from_json(&raw, &trust)
        .unwrap()
        .into_parts();
    let challenge = ControlChallenge::new(administrator).unwrap();
    let proof = sign_control(&[9; 32], &challenge.request_json()).unwrap();
    let authenticated = challenge.verify(&proof.signature).unwrap();

    for hash in ["", &"A".repeat(64), &"a".repeat(63), &"g".repeat(64)] {
        assert_eq!(
            trust.for_configuration(hash).err(),
            Some("invalid_configuration_hash")
        );
    }
    let mut revoked: serde_json::Value = serde_json::from_str(&payload).unwrap();
    revoked["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let revoked_payload = revoked.to_string();
    let expected = trust
        .for_configuration(&configuration_hash(&revoked_payload))
        .unwrap();
    let (wrong_root, _) = signed_payload(&[8; 32], &revoked_payload);
    assert_eq!(
        BootstrapConfiguration::from_json(&wrong_root, &expected).err(),
        Some("bootstrap_verification_failed")
    );

    let mut wrong_id = revoked.clone();
    wrong_id["administrator"]["id"] = serde_json::json!("administrator:other");
    let mut wrong_key = revoked.clone();
    let pair = Ed25519KeyPair::from_seed_unchecked(&[10; 32]).unwrap();
    wrong_key["administrator"]["publicKey"] =
        serde_json::json!(encode_hex(pair.public_key().as_ref()));
    for changed in [wrong_id, wrong_key] {
        let payload = changed.to_string();
        let (raw, _) = signed_payload(&TEST_SEED, &payload);
        let expected = trust
            .for_configuration(&configuration_hash(&payload))
            .unwrap();
        assert_eq!(
            BootstrapConfiguration::from_json(&raw, &expected)
                .unwrap()
                .into_credential_update(&authenticated)
                .err(),
            Some("credential_administrator_changed")
        );
        assert_eq!(current.subject_index(&"1".repeat(64)), Some(0));
        assert_eq!(current.subject_index(&"2".repeat(64)), Some(1));
    }

    let (raw, _) = signed_payload(&TEST_SEED, &revoked_payload);
    let update = BootstrapConfiguration::from_json(&raw, &expected)
        .unwrap()
        .into_credential_update(&authenticated)
        .unwrap();
    assert_eq!(current.apply_restrictions(update), Ok(vec![true, false]));
    assert_eq!(current.subject_index(&"1".repeat(64)), None);
    assert_eq!(current.subject_index(&"2".repeat(64)), Some(1));
}
