use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
pub(crate) fn signed(sequence: u64) -> (Vec<u8>, String, String) {
    let now = epoch().unwrap();
    let value = serde_json::json!({"format":1,"version":"0.1.1","sequence":sequence,"target":TARGET,"flavor":FLAVOR,"sourceRevision":"working-tree","issuedAt":now-1,"expiresAt":now+3600,"files":NAMES.iter().map(|name|serde_json::json!({"name":name,"bytes":4,"sha256":encode_hex(digest(&SHA256,b"test").as_ref())})).collect::<Vec<_>>()});
    sign(value.to_string().as_bytes())
}
pub(crate) fn sign(raw: &[u8]) -> (Vec<u8>, String, String) {
    let pair = Ed25519KeyPair::from_seed_unchecked(&[91; 32]).unwrap();
    let mut message = DOMAIN.to_vec();
    message.extend_from_slice(&(raw.len() as u64).to_be_bytes());
    message.extend_from_slice(raw);
    (
        raw.to_vec(),
        encode_hex(pair.sign(&message).as_ref()),
        encode_hex(pair.public_key().as_ref()),
    )
}
#[test]
fn authenticated_release_rejects_tampering_schema_targets_limits_and_expiry() {
    let (raw, sig, key) = signed(1);
    let release = Release::verify(&raw, &sig, &key, true).unwrap();
    assert_eq!(release.sequence(), 1);
    assert!(release.require_fresh().is_ok());
    assert_eq!(
        Release::verify(&[raw.as_slice(), b" "].concat(), &sig, &key, true).err(),
        Some("update_signature_invalid")
    );
    for (field, value) in [
        ("target", serde_json::json!("other")),
        ("format", 2.into()),
        ("sequence", 0.into()),
        ("version", "v9.0.0".into()),
        ("version", "0.01.1".into()),
        ("version", "0.1.1-preview.1".into()),
        ("extra", true.into()),
        ("flavor", "other".into()),
        ("sourceRevision", "unknown".into()),
        ("expiresAt", 0.into()),
    ] {
        let mut v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        v[field] = value;
        let (raw, sig, key) = sign(v.to_string().as_bytes());
        assert!(Release::verify(&raw, &sig, &key, true).is_err());
    }
    for replacement in [
        serde_json::json!([]),
        serde_json::json!([{"name":"../escape","bytes":4,"sha256":"aa".repeat(32)}]),
        serde_json::json!(vec![
            serde_json::json!({"name":"ekdys-cli","bytes":4,"sha256":"aa".repeat(32)});
            4
        ]),
    ] {
        let mut v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        v["files"] = replacement;
        let (raw, sig, key) = sign(v.to_string().as_bytes());
        assert!(Release::verify(&raw, &sig, &key, true).is_err());
    }
    for bytes in [0, MAX_FILE_BYTES + 1] {
        let mut value: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        value["files"][0]["bytes"] = bytes.into();
        let (raw, sig, key) = sign(value.to_string().as_bytes());
        assert_eq!(
            Release::verify(&raw, &sig, &key, true).err(),
            Some("update_release_invalid")
        );
    }
    let mut oversized: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    for file in oversized["files"].as_array_mut().unwrap() {
        file["bytes"] = MAX_FILE_BYTES.into();
    }
    let (large, sig, key) = sign(oversized.to_string().as_bytes());
    assert_eq!(
        Release::verify(&large, &sig, &key, true).err(),
        Some("update_release_invalid")
    );
    let mut v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    v["issuedAt"] = 1.into();
    v["expiresAt"] = 2.into();
    let (old, sig, key) = sign(v.to_string().as_bytes());
    assert_eq!(
        Release::verify(&old, &sig, &key, true).err(),
        Some("update_release_expired")
    );
    assert!(Release::verify(&old, &sig, &key, false).is_ok());
    let text = std::str::from_utf8(&raw)
        .unwrap()
        .replacen("{", "{\"format\":1,", 1);
    let (duplicate, sig, key) = sign(text.as_bytes());
    assert_eq!(
        Release::verify(&duplicate, &sig, &key, true).err(),
        Some("update_release_invalid")
    );
}
#[test]
fn release_sequence_floor_and_exact_file_integrity_are_enforced() {
    let (raw, sig, key) = signed(2);
    let current = Release::verify(&raw, &sig, &key, true).unwrap();
    assert!(!current.require_newer(Some(&current)).unwrap());
    let (raw, sig, key) = signed(1);
    let old = Release::verify(&raw, &sig, &key, true).unwrap();
    assert_eq!(
        old.require_newer(Some(&current)),
        Err("update_rollback_rejected")
    );
    let (raw, sig, key) = signed(3);
    let new = Release::verify(&raw, &sig, &key, true).unwrap();
    assert!(new.require_newer(Some(&current)).unwrap());
    let mut future: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    future["version"] = "0.2.0".into();
    let (future, sig, key) = sign(future.to_string().as_bytes());
    let future = Release::verify(&future, &sig, &key, true).unwrap();
    assert_eq!(future.version(), "0.2.0");
    assert!(future.require_newer(Some(&current)).unwrap());
    assert!(matches(b"test", &new.files()[0]));
    assert!(!matches(b"tesT", &new.files()[0]));
    assert!(!matches(b"test!", &new.files()[0]));
    let mut v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    v["sequence"] = 2.into();
    v["expiresAt"] = (v["expiresAt"].as_u64().unwrap() - 1).into();
    let (raw, sig, key) = sign(v.to_string().as_bytes());
    let equivocation = Release::verify(&raw, &sig, &key, true).unwrap();
    assert_eq!(
        equivocation.require_newer(Some(&current)),
        Err("update_rollback_rejected")
    );
}
