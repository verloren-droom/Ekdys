mod authorization;
#[cfg(unix)]
mod reconciliation;
mod revocation;
mod sealed;
mod state;
mod updates;

use super::{
    BOOTSTRAP_DOMAIN, BootstrapConfiguration, BootstrapCredentials, BootstrapTrust,
    MAX_BOOTSTRAP_BYTES, MAX_PAYLOAD_BYTES, credential_hash, sign_bootstrap, valid_subject_id,
};
use crate::encoding::{encode_hex, parse_hex};
use ring::{
    digest::{SHA256, digest},
    signature::{Ed25519KeyPair, KeyPair},
};

// This public test seed never represents a deployment signing authority.
const TEST_SEED: [u8; 32] = [7; 32];

// Independent Python hashlib vectors for the exact domain plus ASCII tokens.
pub(crate) const HASHES: [&str; 2] = [
    "8a54ac5a7329491986ebdde5bde743c76a162a11427707cf254fd89f97b28ff1",
    "28c90b65500700307b7d280a94f27ffa444c6a61a27e0d68277aa4beb642c036",
];

fn administrator() -> serde_json::Value {
    let pair = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
    serde_json::json!({
        "id": "administrator:owner",
        "publicKey": encode_hex(pair.public_key().as_ref()),
    })
}

fn configuration_hash(payload: &str) -> String {
    encode_hex(digest(&SHA256, payload.as_bytes()).as_ref())
}

fn current_trust(root: &str, payload: &str) -> BootstrapTrust {
    BootstrapTrust::from_hex(root, &configuration_hash(payload)).unwrap()
}

fn load_credentials(
    raw: &str,
    trust: &BootstrapTrust,
) -> Result<BootstrapCredentials, &'static str> {
    BootstrapConfiguration::from_json(raw, trust).map(|configuration| configuration.into_parts().0)
}

fn configuration<const N: usize>(subjects: [(&str, &str); N]) -> String {
    let subjects = subjects
        .map(|(id, credential_hash)| serde_json::json!({"id":id,"credentialHash":credential_hash}));
    serde_json::json!({
        "administrator": administrator(), "authorizationState": null,
        "authorization": [], "subjects": subjects.as_slice()
    })
    .to_string()
}

fn envelope(payload: &str, signature: &str) -> String {
    serde_json::json!({"payload":payload,"signature":signature}).to_string()
}

fn signed_payload(seed: &[u8; 32], payload: &str) -> (String, BootstrapTrust) {
    let proof = sign_bootstrap(seed, payload).unwrap();
    let trust = current_trust(&proof.public_key, payload);
    (envelope(payload, &proof.signature), trust)
}

#[test]
fn independent_openssl_vector_binds_the_exact_domain_and_payload() {
    // RFC8032 section 7.1 TEST1 seed is a published, non-secret fixture.
    // OpenSSL 4.1.0 independently signed this actual Ekdys message; the expected
    // bytes do not come from ring or from the production verifier under test.
    let seed =
        parse_hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60").unwrap();
    let payload = r#"{"administrator":{"id":"administrator:owner","publicKey":"fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f618"},"subjects":[{"id":"subject:alpha","credentialHash":"1111111111111111111111111111111111111111111111111111111111111111"},{"id":"subject:beta","credentialHash":"2222222222222222222222222222222222222222222222222222222222222222"}]}"#;
    let public_key = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    let expected = "a86982b9169f08223ee82fb5eacde7c629ac75951f722fed5b499be55482b1aafa7abaddd00bd70d78d30baf4e7acf079a89119f93d8cc0ea51aec0aa9186c0f";
    // Preserve the published old-message cryptographic vector, while the
    // production signer/loader now explicitly reject its obsolete schema.
    assert_eq!(
        sign_bootstrap(&seed, payload).err(),
        Some("invalid_credentials")
    );
    let root = parse_hex(public_key).unwrap();
    let (verified, hash) = super::verified_payload(&envelope(payload, expected), &root).unwrap();
    assert_eq!(verified, payload);
    assert_eq!(
        encode_hex(&hash),
        "ad984976edbfe9da30009f2c59a1fe6d3523568fb7615162860741c09977352b"
    );
    let trust = current_trust(public_key, payload);
    assert_eq!(
        load_credentials(&envelope(payload, expected), &trust).err(),
        Some("invalid_credentials")
    );

    // Root independently generated the current-schema vector with OpenSSL
    // 4.1.0 and the same published seed; the literal expected bytes are not
    // calculated by the ring implementation being tested.
    let current_payload = format!(
        "{},\"authorizationState\":null,\"authorization\":[]}}",
        &payload[..payload.len() - 1]
    );
    let current_signature = "21fdcf896d3757a8f7677bf8f52efe7b2eb087a09a0ab5a8c031aa5f61568cb846574c8c967a90ed35156bbde5d04fec39aa21bf2b03a0c8cf59460cdd7b3803";
    let proof = sign_bootstrap(&seed, &current_payload).unwrap();
    assert_eq!(proof.public_key, public_key);
    assert_eq!(proof.signature, current_signature);
    assert_eq!(
        configuration_hash(&current_payload),
        "84e352e7ac3d9e20d8511c57832568a38f1f749f6c5104422f3094466102239d"
    );
    let current = current_trust(public_key, &current_payload);
    assert_eq!(
        load_credentials(&envelope(&current_payload, current_signature), &current)
            .unwrap()
            .subject_ids(),
        ["subject:alpha", "subject:beta"]
    );
    assert!(matches!(
        load_credentials(
            &envelope(&format!("{current_payload} "), current_signature),
            &current
        ),
        Err("bootstrap_verification_failed")
    ));
}

// Only tests may let a trusted signing authority sign invalid subject syntax
// or another purpose. Production signing refuses invalid subject bindings.
fn signed_unchecked_payload(
    seed: &[u8; 32],
    payload: &str,
    domain: &[u8],
) -> (String, BootstrapTrust) {
    let pair = Ed25519KeyPair::from_seed_unchecked(seed).unwrap();
    let mut message = Vec::with_capacity(domain.len() + payload.len());
    message.extend_from_slice(domain);
    message.extend_from_slice(payload.as_bytes());
    let signature = pair.sign(&message);
    let trust = current_trust(&encode_hex(pair.public_key().as_ref()), payload);
    (envelope(payload, &encode_hex(signature.as_ref())), trust)
}

fn credentials_from_payload(payload: &str) -> Result<BootstrapCredentials, &'static str> {
    let (raw, trust) = signed_unchecked_payload(&TEST_SEED, payload, BOOTSTRAP_DOMAIN);
    load_credentials(&raw, &trust)
}

pub(crate) fn from_tokens(tokens: [&str; 2]) -> BootstrapCredentials {
    from_subject_tokens([("subject:1", tokens[0]), ("subject:2", tokens[1])])
}

pub(crate) fn from_subject_tokens<const N: usize>(
    subjects: [(&str, &str); N],
) -> BootstrapCredentials {
    let hashes = subjects.map(|(id, token)| (id, encode_hex(&credential_hash(token))));
    let payload = configuration(hashes.each_ref().map(|(id, hash)| (*id, hash.as_str())));
    let (raw, trust) = signed_payload(&TEST_SEED, &payload);
    load_credentials(&raw, &trust).unwrap()
}

#[test]
fn signed_roster_accepts_one_subject_and_rejects_nonadjacent_duplicates() {
    let single = from_subject_tokens([("subject:solo", &"1".repeat(64))]);
    assert_eq!(single.subject_ids(), ["subject:solo"]);
    assert_eq!(single.subject_index(&"1".repeat(64)), Some(0));

    let third_hash = encode_hex(&credential_hash(&"3".repeat(64)));
    for third in [("subject:1", third_hash.as_str()), ("subject:3", HASHES[0])] {
        let payload = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1]), third]);
        assert_eq!(
            sign_bootstrap(&TEST_SEED, &payload).err(),
            Some("invalid_credentials")
        );
        assert_eq!(
            credentials_from_payload(&payload).err(),
            Some("invalid_credentials")
        );
    }
}

#[test]
fn known_hashes_accept_only_raw_tokens_and_revocation_belongs_to_each_loaded_owner() {
    let raw = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let mut credentials = credentials_from_payload(&raw).unwrap();
    assert_eq!(credentials.subject_ids(), ["subject:1", "subject:2"]);
    for (index, token) in ["1".repeat(64), "2".repeat(64)].iter().enumerate() {
        assert_eq!(credentials.subject_index(token), Some(index));
    }
    for invalid in [
        HASHES[0].to_owned(),
        HASHES[1].to_owned(),
        "3".repeat(64),
        "1".repeat(63),
        "A".repeat(64),
        "１".repeat(64),
    ] {
        assert_eq!(credentials.subject_index(&invalid), None);
        assert_eq!(credentials.subject_index(&"1".repeat(64)), Some(0));
        assert_eq!(credentials.subject_index(&"2".repeat(64)), Some(1));
    }
    credentials.revoke(0);
    credentials.revoke(0);
    assert_eq!(credentials.index_for_id("subject:1"), Some(0));
    assert_eq!(credentials.subject_index(&"1".repeat(64)), None);
    assert_eq!(credentials.subject_index(&"2".repeat(64)), Some(1));
    let fresh = credentials_from_payload(&raw).unwrap();
    assert_eq!(fresh.subject_index(&"1".repeat(64)), Some(0));
    assert_eq!(credentials.subject_index(&"1".repeat(64)), None);
    credentials.revoke(1);
    assert_eq!(credentials.index_for_id("subject:2"), Some(1));
    assert_eq!(credentials.subject_index(&"2".repeat(64)), None);
    assert_eq!(fresh.subject_index(&"2".repeat(64)), Some(1));
    assert_eq!(credentials.subject_ids(), ["subject:1", "subject:2"]);
}

#[test]
fn explicit_subject_binding_survives_reordering_and_changes_only_in_a_new_owner() {
    let first = "1".repeat(64);
    let second = "2".repeat(64);
    let replacement = "3".repeat(64);
    let mut original =
        from_subject_tokens([("subject:resident", &first), ("subject:operator", &second)]);
    let reordered =
        from_subject_tokens([("subject:operator", &second), ("subject:resident", &first)]);
    for (credential, id) in [(&first, "subject:resident"), (&second, "subject:operator")] {
        for owner in [&original, &reordered] {
            let index = owner.subject_index(credential).unwrap();
            assert_eq!(owner.subject_ids()[index], id);
            assert_eq!(owner.index_for_id(id), Some(index));
        }
    }
    assert_eq!(original.subject_index(&first), Some(0));
    assert_eq!(reordered.subject_index(&first), Some(1));
    assert_eq!(original.index_for_id("subject:missing"), None);

    // Loading new deployment material does not mutate or revoke a loaded owner.
    // A stable ID can receive a different verifier in the new instance.
    let mut changed = from_subject_tokens([
        ("subject:resident", &replacement),
        ("subject:operator", &second),
    ]);
    assert_eq!(changed.subject_ids(), original.subject_ids());
    assert_eq!(changed.subject_index(&first), None);
    assert_eq!(changed.subject_index(&replacement), Some(0));
    assert_eq!(original.subject_index(&first), Some(0));
    assert_eq!(original.subject_index(&replacement), None);
    assert_eq!(reordered.subject_index(&first), Some(1));

    let resident = original.index_for_id("subject:resident").unwrap();
    original.revoke(resident);
    original.revoke(resident);
    assert_eq!(original.index_for_id("subject:resident"), Some(resident));
    assert_eq!(original.subject_index(&first), None);
    assert_eq!(original.subject_index(&second), Some(1));
    assert_eq!(changed.subject_index(&replacement), Some(0));
    assert_eq!(reordered.subject_index(&first), Some(1));
    let operator = changed.index_for_id("subject:operator").unwrap();
    changed.revoke(operator);
    assert_eq!(changed.index_for_id("subject:operator"), Some(operator));
    assert_eq!(changed.subject_index(&second), None);
    assert_eq!(changed.subject_index(&replacement), Some(0));
    assert_eq!(original.subject_index(&second), Some(1));
}

#[test]
fn subject_ids_have_one_bounded_ascii_shape_before_credentials_are_installed() {
    let maximum = format!("subject:a{}", "b".repeat(55));
    assert_eq!(maximum.len(), 64);
    for id in [
        "subject:1",
        "subject:alice-2.home",
        "subject:a..--",
        &maximum,
    ] {
        assert!(valid_subject_id(id), "{id:?}");
        let credentials = credentials_from_payload(&configuration([
            (id, HASHES[0]),
            ("subject:other", HASHES[1]),
        ]))
        .unwrap();
        assert_eq!(credentials.subject_ids()[0], id);
        assert_eq!(credentials.index_for_id(id), Some(0));
        assert_eq!(credentials.subject_index(&"1".repeat(64)), Some(0));
    }
    let too_long = format!("{maximum}b");
    for id in [
        "",
        "subject:",
        "Subject:alice",
        "subject:Alice",
        "subject:-alice",
        "subject:.alice",
        "subject:alice_bob",
        "subject:alice/bob",
        "subject:alice\\bob",
        "subject:alice:bob",
        "subject:alice bob",
        " subject:alice",
        "subject:alice\n",
        "subject:alice\0",
        "subject:álice",
        &too_long,
    ] {
        assert!(!valid_subject_id(id), "{id:?}");
        assert!(matches!(
            credentials_from_payload(&configuration([
                (id, HASHES[0]),
                ("subject:other", HASHES[1]),
            ])),
            Err("invalid_credentials")
        ));
    }
}

#[test]
fn ambiguous_legacy_and_invalid_configuration_cannot_replace_an_existing_owner() {
    let raw = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let original = credentials_from_payload(&raw).unwrap();
    let first = serde_json::json!({"id":"subject:1","credentialHash":HASHES[0]});
    let second = serde_json::json!({"id":"subject:2","credentialHash":HASHES[1]});
    let admin_json = administrator();
    let mut invalid = vec![
        serde_json::json!(["1".repeat(64), "2".repeat(64)]).to_string(),
        serde_json::json!({"credentialHashes":HASHES}).to_string(),
        serde_json::json!([first, second]).to_string(),
        "null".into(),
        "{}".into(),
        format!("{{\"authorizationState\":null,\"authorization\":[],\"administrator\":{admin_json},\"subjects\":null}}"),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[]}).to_string(),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[["subject:1", HASHES[0]]]}).to_string(),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[first,second,first]}).to_string(),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[first,first]}).to_string(),
        configuration([("subject:1", HASHES[0]), ("subject:1", HASHES[1])]),
        configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[0])]),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[first,second],"extra":true}).to_string(),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[first,second],"credentialHashes":HASHES}).to_string(),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[first,{"id":"subject:2"}]}).to_string(),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[first,{"credentialHash":HASHES[1]}]}).to_string(),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[first,{"id":2,"credentialHash":HASHES[1]}]}).to_string(),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[first,{"id":"subject:2","credentialHash":0}]}).to_string(),
        serde_json::json!({"administrator": administrator(), "authorizationState":null,"authorization":[], "subjects":[first,{"id":"subject:2","credentialHash":HASHES[1],"extra":true}]}).to_string(),
        format!("{{\"authorizationState\":null,\"authorization\":[],\"administrator\":{admin_json},\"subjects\":[{first},{second}],\"subjects\":[{first},{second}]}}"),
        format!("{{\"authorizationState\":null,\"authorization\":[],\"administrator\":{admin_json},\"subjects\":[{{\"id\":\"subject:1\",\"id\":\"subject:other\",\"credentialHash\":\"{}\"}},{second}]}}", HASHES[0]),
        format!("{{\"authorizationState\":null,\"authorization\":[],\"administrator\":{admin_json},\"subjects\":[{first},{{\"id\":\"subject:2\",\"credentialHash\":\"{0}\",\"credentialHash\":\"{0}\"}}]}}", HASHES[1]),
        format!("{raw}{raw}"),
    ];
    for bad_hash in [
        "a".repeat(63),
        "a".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
        "á".repeat(32),
        format!(" {}", &HASHES[1][1..]),
    ] {
        invalid.push(configuration([
            ("subject:1", HASHES[0]),
            ("subject:2", &bad_hash),
        ]));
    }
    for value in invalid {
        assert!(matches!(
            credentials_from_payload(&value),
            Err("invalid_credentials")
        ));
        assert_eq!(original.subject_index(&"1".repeat(64)), Some(0));
        assert_eq!(original.subject_index(&"2".repeat(64)), Some(1));
        assert_eq!(original.subject_ids(), ["subject:1", "subject:2"]);
    }
    let recovered = credentials_from_payload(&raw).unwrap();
    assert_eq!(recovered.subject_index(&"1".repeat(64)), Some(0));
    assert_eq!(recovered.subject_index(&"2".repeat(64)), Some(1));
}

#[test]
fn trusted_source_rejects_changed_payload_wrong_key_and_wrong_purpose_before_recovery() {
    let payload = configuration([
        ("subject:resident", HASHES[0]),
        ("subject:operator", HASHES[1]),
    ]);
    let (raw, trust) = signed_payload(&TEST_SEED, &payload);
    let mut original = load_credentials(&raw, &trust).unwrap();
    original.revoke(0);
    let proof = sign_bootstrap(&TEST_SEED, &payload).unwrap();
    let replacement = sign_bootstrap(&[8; 32], &payload).unwrap();
    let replacement_trust = current_trust(&replacement.public_key, &payload);
    assert_eq!(
        load_credentials(&raw, &replacement_trust).err(),
        Some("bootstrap_verification_failed")
    );

    let mut changed_signature = proof.signature.clone();
    let changed_digit = if changed_signature.starts_with('0') {
        "1"
    } else {
        "0"
    };
    changed_signature.replace_range(..1, changed_digit);
    let (wrong_purpose, _) =
        signed_unchecked_payload(&TEST_SEED, &payload, b"Ekdys another purpose\0");
    for changed in [
        envelope(
            &payload.replace("subject:resident", "subject:other"),
            &proof.signature,
        ),
        envelope(&payload, &changed_signature),
        wrong_purpose,
        // Authentication precedes subject JSON parsing, even for bad syntax.
        envelope("{invalid", &proof.signature),
    ] {
        assert_eq!(
            load_credentials(&changed, &trust).err(),
            Some("bootstrap_verification_failed")
        );
        assert_eq!(original.subject_index(&"1".repeat(64)), None);
        assert_eq!(original.subject_index(&"2".repeat(64)), Some(1));
        assert_eq!(
            original.subject_ids(),
            ["subject:resident", "subject:operator"]
        );
    }
    let (invalid_subjects, invalid_trust) =
        signed_unchecked_payload(&TEST_SEED, "{invalid", BOOTSTRAP_DOMAIN);
    assert_eq!(
        load_credentials(&invalid_subjects, &trust).err(),
        Some("bootstrap_configuration_mismatch")
    );
    assert_eq!(
        load_credentials(&invalid_subjects, &invalid_trust).err(),
        Some("invalid_credentials")
    );

    let renewed = envelope(&payload, &replacement.signature);
    assert_eq!(
        load_credentials(&renewed, &trust).err(),
        Some("bootstrap_verification_failed")
    );
    let renewed_owner = load_credentials(&renewed, &replacement_trust).unwrap();
    let recovered = load_credentials(&raw, &trust).unwrap();
    for owner in [renewed_owner, recovered] {
        assert_eq!(owner.subject_ids(), original.subject_ids());
        assert_eq!(owner.subject_index(&"1".repeat(64)), Some(0));
        assert_eq!(owner.subject_index(&"2".repeat(64)), Some(1));
    }
    assert_eq!(original.subject_index(&"1".repeat(64)), None);
}

#[test]
fn bootstrap_envelope_and_external_root_reject_ambiguous_legacy_and_wrong_encodings() {
    let payload = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let proof = sign_bootstrap(&TEST_SEED, &payload).unwrap();
    let trust = current_trust(&proof.public_key, &payload);
    assert!(BootstrapTrust::from_hex(&"0".repeat(64), &"0".repeat(64)).is_ok());
    for invalid in [
        "".to_owned(),
        "a".repeat(63),
        "a".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
        "á".repeat(32),
    ] {
        assert_eq!(
            BootstrapTrust::from_hex(&invalid, &configuration_hash(&payload)).err(),
            Some("invalid_bootstrap_key")
        );
        assert_eq!(
            BootstrapTrust::from_hex(&proof.public_key, &invalid).err(),
            Some("invalid_configuration_hash")
        );
        assert_eq!(
            BootstrapTrust::from_hex(&invalid, &invalid).err(),
            Some("invalid_bootstrap_key")
        );
    }

    let quoted_payload = serde_json::to_string(&payload).unwrap();
    let quoted_signature = serde_json::to_string(&proof.signature).unwrap();
    let mut invalid = vec![
        payload.clone(),
        "null".to_owned(),
        "[]".to_owned(),
        "{}".to_owned(),
        format!("{{\"payload\":{quoted_payload}}}"),
        format!("{{\"signature\":{quoted_signature}}}"),
        format!("{{\"payload\":{quoted_payload},\"signature\":{quoted_signature},\"extra\":true}}"),
        format!(
            "{{\"payload\":{quoted_payload},\"payload\":{quoted_payload},\"signature\":{quoted_signature}}}"
        ),
        format!(
            "{{\"payload\":{quoted_payload},\"signature\":{quoted_signature},\"signature\":{quoted_signature}}}"
        ),
    ];
    for bad_payload in [
        serde_json::json!({}),
        serde_json::json!(0),
        serde_json::Value::Null,
    ] {
        invalid.push(
            serde_json::json!({"payload":bad_payload,"signature":proof.signature}).to_string(),
        );
    }
    for bad_signature in [
        serde_json::json!(proof.signature.to_uppercase()),
        serde_json::json!("a".repeat(127)),
        serde_json::json!("a".repeat(129)),
        serde_json::json!("g".repeat(128)),
        serde_json::json!("á".repeat(64)),
        serde_json::json!(0),
        serde_json::Value::Null,
    ] {
        invalid.push(serde_json::json!({"payload":payload,"signature":bad_signature}).to_string());
    }
    for raw in invalid {
        assert_eq!(
            load_credentials(&raw, &trust).err(),
            Some("invalid_bootstrap")
        );
    }
    let recovered = load_credentials(&envelope(&payload, &proof.signature), &trust).unwrap();
    assert_eq!(recovered.subject_index(&"1".repeat(64)), Some(0));
    assert_eq!(recovered.subject_index(&"2".repeat(64)), Some(1));
}

#[test]
fn payload_and_envelope_budgets_reject_without_installing_then_accept_exact_limits() {
    let payload = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let exact_payload = format!(
        "{}{}",
        "\n".repeat(MAX_PAYLOAD_BYTES - payload.len()),
        payload
    );
    assert_eq!(exact_payload.len(), MAX_PAYLOAD_BYTES);
    let proof = sign_bootstrap(&TEST_SEED, &exact_payload).unwrap();
    let trust = current_trust(&proof.public_key, &exact_payload);
    let raw = envelope(&exact_payload, &proof.signature);
    assert!(raw.len() < MAX_BOOTSTRAP_BYTES);
    let exact_envelope = format!("{raw}{}", " ".repeat(MAX_BOOTSTRAP_BYTES - raw.len()));
    assert_eq!(exact_envelope.len(), MAX_BOOTSTRAP_BYTES);
    let owner = load_credentials(&exact_envelope, &trust).unwrap();
    assert_eq!(owner.subject_index(&"1".repeat(64)), Some(0));

    let too_long_payload = format!("{exact_payload} ");
    assert_eq!(
        load_credentials(&envelope(&too_long_payload, &proof.signature), &trust).err(),
        Some("invalid_bootstrap")
    );
    assert_eq!(
        sign_bootstrap(&TEST_SEED, &too_long_payload).err(),
        Some("invalid_bootstrap")
    );
    assert_eq!(
        load_credentials(&format!("{exact_envelope} "), &trust).err(),
        Some("invalid_bootstrap")
    );
    for invalid_payload in ["", "{invalid", "{}", "{\"subjects\":[]}"] {
        assert_eq!(
            sign_bootstrap(&TEST_SEED, invalid_payload).err(),
            Some("invalid_credentials")
        );
    }
    let recovered = load_credentials(&raw, &trust).unwrap();
    assert_eq!(recovered.subject_ids(), owner.subject_ids());
    assert_eq!(recovered.subject_index(&"2".repeat(64)), Some(1));
    let output = serde_json::to_value(proof).unwrap();
    assert_eq!(output.as_object().unwrap().len(), 2);
    assert_eq!(output["publicKey"].as_str().unwrap().len(), 64);
    assert_eq!(output["signature"].as_str().unwrap().len(), 128);
}

#[test]
fn signatures_bind_original_payload_bytes_but_not_outer_json_spelling() {
    let payload = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let proof = sign_bootstrap(&TEST_SEED, &payload).unwrap();
    let trust = current_trust(&proof.public_key, &payload);
    let raw = envelope(&payload, &proof.signature);
    let outer_escaped = raw.replace("subjects", r"\u0073ubjects");
    assert_ne!(outer_escaped, raw);
    for document in [
        raw,
        outer_escaped,
        serde_json::to_string_pretty(
            &serde_json::json!({"signature":proof.signature,"payload":payload}),
        )
        .unwrap(),
    ] {
        let owner = load_credentials(&document, &trust).unwrap();
        assert_eq!(owner.subject_ids(), ["subject:1", "subject:2"]);
        assert_eq!(owner.subject_index(&"1".repeat(64)), Some(0));
    }

    // The inner JSON now has the same meaning but different signed bytes.
    let equivalent_payload = payload.replace("subject:1", r"subject:\u0031");
    assert_ne!(equivalent_payload, payload);
    assert_eq!(
        load_credentials(&envelope(&equivalent_payload, &proof.signature), &trust).err(),
        Some("bootstrap_verification_failed")
    );
    let (renewed, renewed_trust) = signed_payload(&TEST_SEED, &equivalent_payload);
    assert_eq!(
        load_credentials(&renewed, &trust).err(),
        Some("bootstrap_configuration_mismatch")
    );
    let recovered = load_credentials(&renewed, &renewed_trust).unwrap();
    assert_eq!(recovered.subject_ids(), ["subject:1", "subject:2"]);
    assert_eq!(recovered.subject_index(&"1".repeat(64)), Some(0));

    // Signed non-ASCII bytes are not silently normalized into a valid ID.
    let non_ascii_identity = payload.replace("subject:1", "subject:é");
    let (signed, invalid_trust) =
        signed_unchecked_payload(&TEST_SEED, &non_ascii_identity, BOOTSTRAP_DOMAIN);
    assert_eq!(
        load_credentials(&signed, &invalid_trust).err(),
        Some("invalid_credentials")
    );

    let padded_payload = format!("{payload} ");
    let (padded, padded_trust) = signed_payload(&TEST_SEED, &padded_payload);
    assert_eq!(
        load_credentials(&padded, &trust).err(),
        Some("bootstrap_configuration_mismatch")
    );
    assert_eq!(
        load_credentials(&padded, &padded_trust)
            .unwrap()
            .subject_ids(),
        recovered.subject_ids()
    );
}

#[test]
fn independent_current_digest_refuses_old_signed_admin_and_credentials_after_rotation() {
    use crate::authorization::control::{ControlChallenge, sign_control};

    let previous_payload = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let previous_proof = sign_bootstrap(&TEST_SEED, &previous_payload).unwrap();
    let previous_trust = current_trust(&previous_proof.public_key, &previous_payload);
    let previous_raw = envelope(&previous_payload, &previous_proof.signature);
    let (mut previous_credentials, previous_administrator, _) =
        BootstrapConfiguration::from_json(&previous_raw, &previous_trust)
            .unwrap()
            .into_parts();
    let challenge = ControlChallenge::new(previous_administrator).unwrap();
    let proof = sign_control(&[9; 32], &challenge.request_json()).unwrap();
    assert_eq!(challenge.verify(&proof.signature).map(|_| ()), Ok(()));
    assert_eq!(previous_credentials.subject_index(&"1".repeat(64)), Some(0));
    previous_credentials.revoke(0);

    let administrator = Ed25519KeyPair::from_seed_unchecked(&[10; 32]).unwrap();
    let mut current: serde_json::Value = serde_json::from_str(&previous_payload).unwrap();
    current["administrator"]["publicKey"] =
        serde_json::json!(encode_hex(administrator.public_key().as_ref()));
    current["subjects"][0]["credentialHash"] =
        serde_json::json!(encode_hex(&credential_hash(&"3".repeat(64))));
    let current_payload = current.to_string();
    let current_proof = sign_bootstrap(&TEST_SEED, &current_payload).unwrap();
    assert_eq!(current_proof.public_key, previous_proof.public_key);
    let expected_current = current_trust(&current_proof.public_key, &current_payload);
    let current_raw = envelope(&current_payload, &current_proof.signature);

    let reformatted_old = serde_json::to_string_pretty(
        &serde_json::from_str::<serde_json::Value>(&previous_raw).unwrap(),
    )
    .unwrap();
    for old in [previous_raw, reformatted_old] {
        assert_eq!(
            BootstrapConfiguration::from_json(&old, &expected_current).err(),
            Some("bootstrap_configuration_mismatch")
        );
        assert_eq!(previous_credentials.subject_index(&"1".repeat(64)), None);
        assert_eq!(previous_credentials.subject_index(&"2".repeat(64)), Some(1));
    }
    assert_eq!(
        BootstrapConfiguration::from_json(&current_raw, &previous_trust).err(),
        Some("bootstrap_configuration_mismatch")
    );
    let (current_credentials, administrator, _) =
        BootstrapConfiguration::from_json(&current_raw, &expected_current)
            .unwrap()
            .into_parts();
    assert_eq!(current_credentials.subject_index(&"1".repeat(64)), None);
    assert_eq!(current_credentials.subject_index(&"3".repeat(64)), Some(0));
    assert_eq!(current_credentials.subject_index(&"2".repeat(64)), Some(1));
    assert_eq!(
        current_credentials.subject_ids(),
        previous_credentials.subject_ids()
    );
    let challenge = ControlChallenge::new(administrator).unwrap();
    let request = challenge.request_json();
    let parsed: serde_json::Value = serde_json::from_str(&request).unwrap();
    assert_eq!(
        parsed["configurationHash"],
        configuration_hash(&current_payload)
    );
    let old_administrator_proof = sign_control(&[9; 32], &request).unwrap();
    assert_eq!(
        challenge
            .verify(&old_administrator_proof.signature)
            .map(|_| ()),
        Err("control_authentication_failed")
    );

    let (_, administrator, _) = BootstrapConfiguration::from_json(&current_raw, &expected_current)
        .unwrap()
        .into_parts();
    let challenge = ControlChallenge::new(administrator).unwrap();
    let proof = sign_control(&[10; 32], &challenge.request_json()).unwrap();
    assert_eq!(challenge.verify(&proof.signature).map(|_| ()), Ok(()));
    assert_eq!(previous_credentials.subject_index(&"1".repeat(64)), None);
    assert_eq!(current_credentials.subject_index(&"3".repeat(64)), Some(0));
}

#[test]
fn administrator_binding_is_strict_separate_from_clients_and_cannot_reuse_the_root() {
    use crate::authorization::control::ControlChallenge;

    let payload = configuration([("subject:1", HASHES[0]), ("subject:2", HASHES[1])]);
    let original = credentials_from_payload(&payload).unwrap();
    let baseline: serde_json::Value = serde_json::from_str(&payload).unwrap();
    let mut invalid = Vec::new();
    let mut missing = baseline.clone();
    missing.as_object_mut().unwrap().remove("administrator");
    invalid.push(missing.to_string());
    for administrator in [
        serde_json::Value::Null,
        serde_json::json!([]),
        serde_json::json!({}),
        serde_json::json!({"id":"administrator:owner"}),
        serde_json::json!({"publicKey":baseline["administrator"]["publicKey"]}),
        serde_json::json!({"id":"administrator:owner","publicKey":baseline["administrator"]["publicKey"],"role":"all"}),
    ] {
        let mut changed = baseline.clone();
        changed["administrator"] = administrator;
        invalid.push(changed.to_string());
    }
    let maximum = format!("administrator:a{}", "b".repeat(49));
    assert_eq!(maximum.len(), 64);
    for id in [
        "",
        "administrator:",
        "subject:owner",
        "Administrator:owner",
        "administrator:Owner",
        "administrator:-owner",
        "administrator:.owner",
        "administrator:owner_name",
        "administrator:owner/name",
        "administrator:owner name",
        "administrator:owner\n",
        "administrator:é",
        &format!("{maximum}b"),
    ] {
        let mut changed = baseline.clone();
        changed["administrator"]["id"] = serde_json::json!(id);
        invalid.push(changed.to_string());
    }
    let root = Ed25519KeyPair::from_seed_unchecked(&TEST_SEED).unwrap();
    for public_key in [
        "a".repeat(63),
        "a".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
        "é".repeat(32),
        encode_hex(root.public_key().as_ref()),
    ] {
        let mut changed = baseline.clone();
        changed["administrator"]["publicKey"] = serde_json::json!(public_key);
        invalid.push(changed.to_string());
    }
    let administrator = &baseline["administrator"];
    let subjects = &baseline["subjects"];
    let public_key = &administrator["publicKey"];
    invalid.push(format!(
        "{{\"authorizationState\":null,\"authorization\":[],\"administrator\":{administrator},\"administrator\":{administrator},\"subjects\":{subjects}}}"
    ));
    invalid.push(format!(
        "{{\"authorizationState\":null,\"authorization\":[],\"administrator\":{{\"id\":\"administrator:owner\",\"id\":\"administrator:other\",\"publicKey\":{public_key}}},\"subjects\":{subjects}}}"
    ));
    invalid.push(format!(
        "{{\"authorizationState\":null,\"authorization\":[],\"administrator\":{{\"id\":\"administrator:owner\",\"publicKey\":{public_key},\"publicKey\":{public_key}}},\"subjects\":{subjects}}}"
    ));
    for changed in invalid {
        assert_eq!(
            sign_bootstrap(&TEST_SEED, &changed).err(),
            Some("invalid_credentials")
        );
        let (raw, trust) = signed_unchecked_payload(&TEST_SEED, &changed, BOOTSTRAP_DOMAIN);
        assert_eq!(
            BootstrapConfiguration::from_json(&raw, &trust).err(),
            Some("invalid_credentials")
        );
        assert_eq!(original.subject_index(&"1".repeat(64)), Some(0));
        assert_eq!(original.subject_index(&"2".repeat(64)), Some(1));
    }
    for id in [
        "administrator:owner",
        "administrator:owner-2.home",
        &maximum,
    ] {
        let mut changed = baseline.clone();
        changed["administrator"]["id"] = serde_json::json!(id);
        let (raw, trust) = signed_payload(&TEST_SEED, &changed.to_string());
        let (credentials, administrator, _) = BootstrapConfiguration::from_json(&raw, &trust)
            .unwrap()
            .into_parts();
        let challenge = ControlChallenge::new(administrator).unwrap();
        let request: serde_json::Value = serde_json::from_str(&challenge.request_json()).unwrap();
        assert_eq!(request["administrator"], id);
        assert_eq!(credentials.subject_ids(), original.subject_ids());
        assert_eq!(credentials.subject_index(&"1".repeat(64)), Some(0));
    }
}
