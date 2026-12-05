use super::*;

fn match_expectations(
    raw: &str,
    previous: &BootstrapTrust,
    proposed: &BootstrapTrust,
) -> Result<(bool, bool), &'static str> {
    BootstrapConfiguration::from_expectations(raw, previous, proposed).map(|(_, matches)| matches)
}

#[test]
fn reconciliation_verifies_the_root_then_either_pin_then_schema_without_widening_startup() {
    let payload = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let (raw, previous) = signed_payload(&TEST_SEED, &payload);
    let mut restricted: serde_json::Value = serde_json::from_str(&payload).unwrap();
    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let (proposed_raw, proposed) = signed_payload(&TEST_SEED, &restricted.to_string());
    assert_eq!(
        match_expectations(&raw, &previous, &proposed),
        Ok((true, false))
    );
    assert_eq!(
        match_expectations(&proposed_raw, &previous, &proposed),
        Ok((false, true))
    );
    assert_eq!(
        BootstrapConfiguration::from_json(&proposed_raw, &previous).err(),
        Some("bootstrap_configuration_mismatch")
    );
    let (invalid, invalid_trust) =
        signed_unchecked_payload(&TEST_SEED, "{invalid", BOOTSTRAP_DOMAIN);
    assert_eq!(
        match_expectations(&invalid, &previous, &proposed),
        Err("bootstrap_configuration_mismatch")
    );
    assert_eq!(
        match_expectations(&invalid, &previous, &invalid_trust),
        Err("invalid_credentials")
    );
    let (wrong_root, _) = signed_payload(&[8; 32], &payload);
    assert_eq!(
        match_expectations(&wrong_root, &previous, &proposed),
        Err("bootstrap_verification_failed")
    );
    assert_eq!(
        match_expectations(&raw, &previous, &previous),
        Ok((true, true))
    );
    let recovered = BootstrapConfiguration::from_json(&raw, &previous).unwrap();
    assert_eq!(
        recovered.into_parts().0.subject_ids(),
        ["subject:1", "subject:2"]
    );
}
