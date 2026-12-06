use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};

fn pair() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[19; 32]).unwrap()
}
fn record() -> serde_json::Value {
    serde_json::json!({"version":1,"sequence":7,"issuedAt":100,"expiresAt":200,"pluginId":"ekdys.probe-js","packageVersion":"0.1.1","target":"portable-js","disposition":{"status":"active","archiveSha256":"ab".repeat(32),"packageSha256":"cd".repeat(32)}})
}
fn signed(raw: &str, sequence: &str) -> (ReleaseSelection, String) {
    let pair = pair();
    let hash = encode_hex(digest(&SHA256, raw.as_bytes()).as_ref());
    let selected =
        ReleaseSelection::new(&encode_hex(pair.public_key().as_ref()), &hash, sequence).unwrap();
    let mut message = DOMAIN.to_vec();
    message.extend_from_slice(&(raw.len() as u64).to_be_bytes());
    message.extend_from_slice(raw.as_bytes());
    (selected, encode_hex(pair.sign(&message).as_ref()))
}
#[test]
fn exact_selection_signature_sequence_and_revocation_cannot_be_substituted() {
    let raw = record().to_string();
    let (selected, signature) = signed(&raw, "7");
    let now = Instant::now();
    let release = selected.verify_at(&raw, &signature, 150, now).unwrap();
    assert_eq!(release.package_sha256(), "cd".repeat(32));
    assert_eq!(
        selected
            .verify_at(&format!("{raw} "), &signature, 150, now)
            .err(),
        Some("package_release_reference_mismatch")
    );
    assert_eq!(
        selected.verify_at(&raw, &"0".repeat(128), 150, now).err(),
        Some("package_release_signature_invalid")
    );
    let (wrong_sequence, _) = signed(&raw, "8");
    assert_eq!(
        wrong_sequence.verify_at(&raw, &signature, 150, now).err(),
        Some("package_release_sequence_mismatch")
    );
    let mut revoked = record();
    revoked["sequence"] = 8.into();
    revoked["disposition"] = serde_json::json!({"status":"revoked"});
    let revoked = revoked.to_string();
    let (current, signature) = signed(&revoked, "8");
    assert_eq!(
        current.verify_at(&raw, &signature, 150, now).err(),
        Some("package_release_reference_mismatch")
    );
    assert_eq!(
        current.verify_at(&revoked, &signature, 150, now).err(),
        Some("package_release_revoked")
    );
    // New explicit trusted release selection recovers without accepting the old
    // metadata as current or learning a trust root from that candidate.
    let mut next = record();
    next["sequence"] = 9.into();
    let raw = next.to_string();
    let (selected, signature) = signed(&raw, "9");
    assert!(selected.verify_at(&raw, &signature, 150, now).is_ok());
}
#[test]
fn authenticated_structure_time_bounds_and_monotonic_expiration_fail_closed() {
    let raw = record().to_string();
    let (selected, signature) = signed(&raw, "7");
    for now in [99, 200, u64::MAX] {
        assert_eq!(
            selected
                .verify_at(&raw, &signature, now, Instant::now())
                .err(),
            Some("package_release_expired")
        );
    }
    let now = epoch().unwrap();
    let mut current = record();
    current["issuedAt"] = (now - 1).into();
    current["expiresAt"] = (now + 30).into();
    let current = current.to_string();
    let (current_selection, current_signature) = signed(&current, "7");
    let release = current_selection
        .verify_at(
            &current,
            &current_signature,
            now,
            Instant::now() - Duration::from_secs(60),
        )
        .unwrap();
    assert_eq!(release.require_current(), Err("package_release_expired"));
    for (field, value) in [
        ("version", 2.into()),
        ("target", "native".into()),
        ("packageVersion", "0.02.0".into()),
        ("pluginId", "../x".into()),
        ("expiresAt", 86501.into()),
        ("extra", true.into()),
    ] {
        let mut input = record();
        input[field] = value;
        let raw = input.to_string();
        let (selected, signature) = signed(&raw, "7");
        assert_eq!(
            selected
                .verify_at(&raw, &signature, 150, Instant::now())
                .err(),
            Some(INVALID),
            "{field}"
        );
    }
    for raw in [
        raw.replacen("\"version\":1", "\"version\":1,\"version\":1", 1),
        serde_json::json!([
            1,
            7,
            100,
            200,
            "ekdys.probe-js",
            "0.1.1",
            "portable-js",
            record()["disposition"]
        ])
        .to_string(),
        " ".repeat(MAX_RELEASE_BYTES + 1),
    ] {
        let (selected, signature) = signed(&raw, "7");
        assert_eq!(
            selected
                .verify_at(&raw, &signature, 150, Instant::now())
                .err(),
            Some(INVALID)
        );
    }
    for sequence in ["0", "07", "+7", "-1", "18446744073709551616"] {
        assert!(
            ReleaseSelection::new(
                &encode_hex(pair().public_key().as_ref()),
                &"0".repeat(64),
                sequence
            )
            .is_err()
        );
    }
}

#[test]
fn signed_package_version_must_match_the_actual_manifest() {
    let package = Package::from_parts(
        r#"{"formatVersion":1,"id":"ekdys.probe-js","version":"0.2.0","publisher":"dev.test","apiVersion":1,"target":"server","entry":"plugin.js","permissions":[]}"#,
        "globalThis.handle = x => x;".into(),
    ).unwrap();
    let mut value = record();
    value["disposition"]["packageSha256"] = encode_hex(&package.sha256).into();
    for (version, expected) in [
        ("0.1.1", Err("package_release_artifact_mismatch")),
        ("0.2.0", Ok(())),
    ] {
        value["packageVersion"] = version.into();
        let raw = value.to_string();
        let (selected, signature) = signed(&raw, "7");
        let release = selected
            .verify_at(&raw, &signature, 150, Instant::now())
            .unwrap();
        assert_eq!(package.require_selected_release(&release), expected);
    }
}
