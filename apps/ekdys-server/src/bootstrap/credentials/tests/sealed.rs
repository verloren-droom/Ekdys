use super::*;
use crate::authorization::sealed::AuthorizationKey;
use serde_json::{Value, json};
use zeroize::Zeroizing;

#[test]
fn sealed_binding_preserves_subject_order_and_credential_restriction_but_rejects_identity_rebinding()
 {
    let key = AuthorizationKey::new(Zeroizing::new([0x62; 32]));
    let payload = configuration([
        ("subject:alpha", HASHES[0]),
        ("subject:beta", HASHES[1]),
        (
            "subject:gamma",
            &encode_hex(&credential_hash(&"3".repeat(64))),
        ),
    ]);
    let (raw, trust) = signed_payload(&TEST_SEED, &payload);
    let original = BootstrapConfiguration::from_json(&raw, &trust).unwrap();
    let ciphertext = original.seal_authorization(&key, 1).unwrap();
    let mut sealed: Value = serde_json::from_str(&payload).unwrap();
    sealed["authorization"] = json!({"sealed":ciphertext});
    let load = |payload: &Value, seed: &[u8; 32]| {
        let (raw, trust) = signed_payload(seed, &payload.to_string());
        BootstrapConfiguration::from_json(&raw, &trust).unwrap()
    };
    let locked = load(&sealed, &TEST_SEED);
    assert!(locked.requires_authorization_key());
    assert!(
        !locked
            .unlock_authorization(&key)
            .unwrap()
            .requires_authorization_key()
    );
    let mut reordered = sealed.clone();
    reordered["subjects"]
        .as_array_mut()
        .unwrap()
        .rotate_right(1);
    assert!(
        load(&reordered, &TEST_SEED)
            .unlock_authorization(&key)
            .is_ok()
    );
    reordered["subjects"][0]["credentialHash"] = Value::Null;
    assert!(
        load(&reordered, &TEST_SEED)
            .unlock_authorization(&key)
            .is_ok()
    );

    let mut other_administrator = sealed.clone();
    other_administrator["administrator"]["id"] = json!("administrator:other");
    let mut other_subject = sealed.clone();
    other_subject["subjects"][0]["id"] = json!("subject:other");
    let mut other_administrator_key = sealed.clone();
    other_administrator_key["administrator"]["publicKey"] = json!("42".repeat(32));
    let mut missing_subject = sealed.clone();
    missing_subject["subjects"].as_array_mut().unwrap().pop();
    for changed in [
        other_administrator,
        other_subject,
        other_administrator_key,
        missing_subject,
    ] {
        assert_eq!(
            load(&changed, &TEST_SEED).unlock_authorization(&key).err(),
            Some("authorization_integrity")
        );
    }
    assert_eq!(
        load(&sealed, &[0x17; 32]).unlock_authorization(&key).err(),
        Some("authorization_integrity")
    );
    assert!(load(&sealed, &TEST_SEED).unlock_authorization(&key).is_ok());
}
