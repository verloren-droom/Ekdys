use super::{
    CONTROL_DOMAIN, ControlChallenge, ControlRequest, MAX_CONTROL_REQUEST_BYTES, control_message,
    sign_control,
};
use crate::bootstrap::credentials::{
    BootstrapConfiguration, BootstrapCredentials, BootstrapTrust, sign_bootstrap,
};
use crate::encoding::encode_hex;
use ring::{
    digest::{SHA256, digest},
    signature::{Ed25519KeyPair, KeyPair},
};

// Published synthetic fixtures, never a deployment authority.
const ROOT_SEED: [u8; 32] = [7; 32];
const ADMINISTRATOR_SEED: [u8; 32] = [9; 32];

fn payload() -> String {
    let administrator = Ed25519KeyPair::from_seed_unchecked(&ADMINISTRATOR_SEED).unwrap();
    serde_json::json!({
        "administrator": {
            "id": "administrator:owner",
            "publicKey": encode_hex(administrator.public_key().as_ref()),
        },
        "authorizationState":null,"authorization": [],
        "subjects": [
            {"id":"subject:resident","credentialHash": "a".repeat(64)},
            {"id":"subject:operator","credentialHash": "b".repeat(64)},
        ],
    })
    .to_string()
}

fn start(payload: &str) -> (BootstrapCredentials, ControlChallenge) {
    let proof = sign_bootstrap(&ROOT_SEED, payload).unwrap();
    let trust = BootstrapTrust::from_hex(
        &proof.public_key,
        &encode_hex(digest(&SHA256, payload.as_bytes()).as_ref()),
    )
    .unwrap();
    let raw = serde_json::json!({"payload":payload,"signature":proof.signature}).to_string();
    let (credentials, identity, _) = BootstrapConfiguration::from_json(&raw, &trust)
        .unwrap()
        .into_parts();
    (credentials, ControlChallenge::new(identity).unwrap())
}

#[test]
fn each_start_binds_the_verified_payload_and_a_new_challenge_before_fresh_authentication() {
    let payload = payload();
    let (credentials, first) = start(&payload);
    let first_request = first.request_json();
    let parsed: serde_json::Value = serde_json::from_str(&first_request).unwrap();
    assert_eq!(parsed.as_object().unwrap().len(), 3);
    assert_eq!(parsed["administrator"], "administrator:owner");
    assert_eq!(
        parsed["configurationHash"],
        encode_hex(digest(&SHA256, payload.as_bytes()).as_ref())
    );
    let first_proof = sign_control(&ADMINISTRATOR_SEED, &first_request).unwrap();
    assert_eq!(first.verify(&first_proof.signature).map(|_| ()), Ok(()));
    assert_eq!(
        credentials.subject_ids(),
        ["subject:resident", "subject:operator"]
    );

    // verify consumes the first challenge, so it cannot be verified again.
    // A restarted owner has a fresh nonce and refuses the old proof.
    let (_, restarted) = start(&payload);
    let request: serde_json::Value = serde_json::from_str(&restarted.request_json()).unwrap();
    assert_ne!(request["nonce"], parsed["nonce"]);
    assert_eq!(request["configurationHash"], parsed["configurationHash"]);
    assert_eq!(
        restarted.verify(&first_proof.signature).map(|_| ()),
        Err("control_authentication_failed")
    );

    let changed_payload = format!("{payload} ");
    let (_, changed) = start(&changed_payload);
    let changed_request = changed.request_json();
    let request: serde_json::Value = serde_json::from_str(&changed_request).unwrap();
    assert_ne!(request["configurationHash"], parsed["configurationHash"]);
    let proof = sign_control(&ADMINISTRATOR_SEED, &changed_request).unwrap();
    assert_eq!(changed.verify(&proof.signature).map(|_| ()), Ok(()));
    let serialized = serde_json::to_value(proof).unwrap();
    assert_eq!(serialized.as_object().unwrap().len(), 2);
    assert_eq!(serialized["publicKey"].as_str().unwrap().len(), 64);
    assert_eq!(serialized["signature"].as_str().unwrap().len(), 128);
}

#[test]
fn changed_nonce_configuration_administrator_key_and_purpose_refuse_then_new_proof_recovers() {
    let payload = payload();
    for field in ["nonce", "configurationHash", "administrator"] {
        let (_, challenge) = start(&payload);
        let mut request: serde_json::Value =
            serde_json::from_str(&challenge.request_json()).unwrap();
        request[field] = serde_json::json!(if field == "administrator" {
            "administrator:other".to_owned()
        } else {
            "0".repeat(64)
        });
        let proof = sign_control(&ADMINISTRATOR_SEED, &request.to_string()).unwrap();
        assert_eq!(
            challenge.verify(&proof.signature).map(|_| ()),
            Err("control_authentication_failed")
        );
        let (_, recovered) = start(&payload);
        let proof = sign_control(&ADMINISTRATOR_SEED, &recovered.request_json()).unwrap();
        assert_eq!(recovered.verify(&proof.signature).map(|_| ()), Ok(()));
    }
    let (_, wrong_key) = start(&payload);
    let proof = sign_control(&ROOT_SEED, &wrong_key.request_json()).unwrap();
    assert_eq!(
        wrong_key.verify(&proof.signature).map(|_| ()),
        Err("control_authentication_failed")
    );

    let (_, wrong_purpose) = start(&payload);
    let original = control_message(
        &wrong_purpose.identity.id,
        &wrong_purpose.nonce,
        &wrong_purpose.identity.configuration_hash,
    );
    let mut message = b"Ekdys bootstrap configuration\0".to_vec();
    message.extend_from_slice(&original[CONTROL_DOMAIN.len()..]);
    let pair = Ed25519KeyPair::from_seed_unchecked(&ADMINISTRATOR_SEED).unwrap();
    let proof = encode_hex(pair.sign(&message).as_ref());
    assert_eq!(
        wrong_purpose.verify(&proof).map(|_| ()),
        Err("control_authentication_failed")
    );
    let (_, recovered) = start(&payload);
    let proof = sign_control(&ADMINISTRATOR_SEED, &recovered.request_json()).unwrap();
    assert_eq!(recovered.verify(&proof.signature).map(|_| ()), Ok(()));
}

#[test]
fn request_schema_encoding_and_exact_budget_are_checked_before_signing_then_recover() {
    let payload = payload();
    let (_, challenge) = start(&payload);
    let request = challenge.request_json();
    let parsed: serde_json::Value = serde_json::from_str(&request).unwrap();
    let administrator = &parsed["administrator"];
    let nonce = &parsed["nonce"];
    let hash = &parsed["configurationHash"];
    let mut invalid = vec![
        "".to_owned(),
        "null".to_owned(),
        "[]".to_owned(),
        "{}".to_owned(),
        format!("{request}{request}"),
        format!(
            "{{\"administrator\":{administrator},\"administrator\":{administrator},\"nonce\":{nonce},\"configurationHash\":{hash}}}"
        ),
        format!(
            "{{\"administrator\":{administrator},\"nonce\":{nonce},\"nonce\":{nonce},\"configurationHash\":{hash}}}"
        ),
        format!(
            "{{\"administrator\":{administrator},\"nonce\":{nonce},\"configurationHash\":{hash},\"configurationHash\":{hash}}}"
        ),
    ];
    for field in ["administrator", "nonce", "configurationHash"] {
        let mut missing = parsed.clone();
        missing.as_object_mut().unwrap().remove(field);
        invalid.push(missing.to_string());
        for value in [
            serde_json::Value::Null,
            serde_json::json!(0),
            serde_json::json!({}),
        ] {
            let mut changed = parsed.clone();
            changed[field] = value;
            invalid.push(changed.to_string());
        }
    }
    for id in [
        "subject:owner",
        "administrator:",
        "administrator:Owner",
        "administrator:-owner",
        "administrator:é",
    ] {
        let mut changed = parsed.clone();
        changed["administrator"] = serde_json::json!(id);
        invalid.push(changed.to_string());
    }
    for field in ["nonce", "configurationHash"] {
        for value in [
            "a".repeat(63),
            "a".repeat(65),
            "A".repeat(64),
            "g".repeat(64),
            "é".repeat(32),
        ] {
            let mut changed = parsed.clone();
            changed[field] = serde_json::json!(value);
            invalid.push(changed.to_string());
        }
    }
    let mut extra = parsed.clone();
    extra["publicKey"] = serde_json::json!("a".repeat(64));
    invalid.push(extra.to_string());
    for raw in invalid {
        assert_eq!(
            ControlRequest::from_json(&raw).err(),
            Some("invalid_control_request")
        );
        assert_eq!(
            sign_control(&ADMINISTRATOR_SEED, &raw).err(),
            Some("invalid_control_request")
        );
    }
    let at_limit = format!(
        "{request}{}",
        " ".repeat(MAX_CONTROL_REQUEST_BYTES - request.len())
    );
    assert_eq!(at_limit.len(), MAX_CONTROL_REQUEST_BYTES);
    let proof = sign_control(&ADMINISTRATOR_SEED, &at_limit).unwrap();
    assert_eq!(challenge.verify(&proof.signature).map(|_| ()), Ok(()));
    assert_eq!(
        sign_control(&ADMINISTRATOR_SEED, &format!("{at_limit} ")).err(),
        Some("invalid_control_request")
    );
    let (_, recovered) = start(&payload);
    let proof = sign_control(&ADMINISTRATOR_SEED, &recovered.request_json()).unwrap();
    assert_eq!(recovered.verify(&proof.signature).map(|_| ()), Ok(()));
}

#[test]
fn proof_encoding_failure_consumes_only_its_challenge_and_fresh_authentication_recovers() {
    let payload = payload();
    for invalid in [
        "".to_owned(),
        "a".repeat(127),
        "a".repeat(129),
        "A".repeat(128),
        "g".repeat(128),
        "é".repeat(64),
    ] {
        let (_, challenge) = start(&payload);
        assert_eq!(
            challenge.verify(&invalid).map(|_| ()),
            Err("invalid_control_proof")
        );
        let (_, recovered) = start(&payload);
        let proof = sign_control(&ADMINISTRATOR_SEED, &recovered.request_json()).unwrap();
        assert_eq!(recovered.verify(&proof.signature).map(|_| ()), Ok(()));
    }
    let (_, challenge) = start(&payload);
    assert_eq!(
        challenge.verify(&"0".repeat(128)).map(|_| ()),
        Err("control_authentication_failed")
    );
    let (_, recovered) = start(&payload);
    let proof = sign_control(&ADMINISTRATOR_SEED, &recovered.request_json()).unwrap();
    assert_eq!(recovered.verify(&proof.signature).map(|_| ()), Ok(()));
}

#[test]
fn independent_openssl_vector_validates_the_actual_control_transcript() {
    // Public synthetic fixture, independently signed using OpenSSL 4.1.0.
    let nonce = [49; 32];
    let configuration_hash = crate::encoding::parse_hex(
        "ad984976edbfe9da30009f2c59a1fe6d3523568fb7615162860741c09977352b",
    )
    .unwrap();
    let public_key = crate::encoding::parse_hex(
        "fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f618",
    )
    .unwrap();
    let expected = "78d2b309a506ff24327ecd515e242d4db40ee9a267fbcd296cf8d8203ca8223e6c34d80f11b14e2bfff311a4c0f844b737905a6d42b7e772a4313e793e1c3809";
    let challenge = ControlChallenge {
        identity: super::ControlIdentity::from_configuration(
            "administrator:owner".into(),
            public_key,
            configuration_hash,
        ),
        nonce,
    };
    let proof = sign_control(&ADMINISTRATOR_SEED, &challenge.request_json()).unwrap();
    assert_eq!(
        proof.public_key,
        "fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f618"
    );
    assert_eq!(proof.signature, expected);
    assert_eq!(challenge.verify(expected).map(|_| ()), Ok(()));
}
