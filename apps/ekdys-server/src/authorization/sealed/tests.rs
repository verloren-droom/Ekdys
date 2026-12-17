use super::*;
use crate::{encoding::parse_hex, test_support::package};
use ekdys_core::{Consent, Host};
use serde_json::{Value, json};
use std::time::Duration;

const MANIFEST: &str = include_str!("../../../../../tests/fixtures/plugins/chat-ts/plugin.json");
const SOURCE: &str = include_str!("../../../../../tests/fixtures/plugins/chat-ts/plugin.js");
const BINDING: [u8; 32] = [0x41; 32];

fn key() -> AuthorizationKey {
    AuthorizationKey::new(Zeroizing::new([0x73; 32]))
}

fn public_policy(allowed: bool) -> AuthorizationPolicy {
    let package = package(MANIFEST, SOURCE);
    let capabilities = if allowed {
        json!(["host.app.handle"])
    } else {
        json!([])
    };
    AuthorizationPolicy::from_value(json!([{
        "id": package.manifest().name,
        "packageHash": encode_hex(package.sha256()),
        "capabilities": capabilities,
    }]))
    .unwrap()
}

fn sealed(key: &AuthorizationKey, allowed: bool, revision: u64) -> AuthorizationPolicy {
    let envelope = key
        .seal(&public_policy(allowed), &BINDING, revision)
        .unwrap();
    AuthorizationPolicy::from_value(json!({"sealed":envelope})).unwrap()
}

#[test]
fn restart_keeps_confidential_restriction_and_fresh_host_cannot_restore_revoked_capability() {
    let original = key();
    let authorized = sealed(&original, true, 1);
    let package = package(MANIFEST, SOURCE);
    assert_eq!(
        authorized.allowed_capabilities(&package),
        Err("authorization_key_required")
    );
    let policy = original.open(&authorized, &BINDING).unwrap();
    let mut host = Host::new().unwrap();
    host.install(package.manifest().clone()).unwrap();
    host.restrict_capabilities(&[(
        &package.manifest().name,
        policy.allowed_capabilities(&package).unwrap(),
    )])
    .unwrap();
    assert_eq!(
        host.enable(&package.manifest().name).unwrap_err().code(),
        "permission_denied"
    );
    host.decide(
        &package.manifest().name,
        Capability::AppHandle,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    host.enable(&package.manifest().name).unwrap();
    let old = host
        .begin_call(&package.manifest().name, Capability::AppHandle)
        .unwrap();
    let revoked = sealed(&original, false, 2);
    revoked
        .require_restriction_with_key(&authorized, &original, &BINDING)
        .unwrap();
    let restriction = original.open(&revoked, &BINDING).unwrap();
    host.restrict_capabilities(&[(
        &package.manifest().name,
        restriction.allowed_capabilities(&package).unwrap(),
    )])
    .unwrap();
    assert!(
        host.finish_call(&package.manifest().name, old, Capability::AppHandle)
            .is_err()
    );
    drop(original);
    drop(host);
    // The next process gets an externally supplied key, never a reset copy of
    // MemoryKey or an authorization grant serialized from the previous Host.
    let restarted = key();
    let policy = revoked.unlock(&restarted, &BINDING).unwrap();
    let mut host = Host::new().unwrap();
    host.install(package.manifest().clone()).unwrap();
    host.restrict_capabilities(&[(
        &package.manifest().name,
        policy.allowed_capabilities(&package).unwrap(),
    )])
    .unwrap();
    assert_eq!(
        host.decide(
            &package.manifest().name,
            Capability::AppHandle,
            Consent::Allow,
            Duration::from_secs(60),
        )
        .unwrap_err()
        .code(),
        "policy_denied"
    );
}

#[test]
fn every_envelope_region_wrong_key_and_wrong_context_fail_before_policy_delivery() {
    let key = key();
    let policy = sealed(&key, true, 1);
    let PolicyMode::Sealed(original) = &policy.mode else {
        panic!("expected sealed policy");
    };
    for index in [
        0,
        SALT_BYTES - 1,
        SALT_BYTES,
        ENVELOPE_BYTES - TAG_BYTES,
        ENVELOPE_BYTES - 1,
    ] {
        let mut changed = **original;
        changed[index] ^= 1;
        let tampered = AuthorizationPolicy {
            mode: PolicyMode::Sealed(Box::new(changed)),
        };
        assert_eq!(
            key.open(&tampered, &BINDING),
            Err("authorization_integrity")
        );
    }
    let other_key = AuthorizationKey::new(Zeroizing::new([0x74; 32]));
    assert_eq!(
        other_key.open(&policy, &BINDING),
        Err("authorization_integrity")
    );
    let mut other_binding = BINDING;
    other_binding[0] ^= 1;
    assert_eq!(
        key.open(&policy, &other_binding),
        Err("authorization_integrity")
    );
    assert!(key.open(&policy, &BINDING).is_ok());
    for policy in [&policy, &key.open(&policy, &BINDING).unwrap()] {
        let diagnostic = format!("{policy:?}");
        assert!(!diagnostic.contains("dev."));
        assert!(!diagnostic.contains("host.app.handle"));
    }
}

#[test]
fn confidential_publication_checks_revisions_restrictions_and_refuses_public_downgrade() {
    let key = key();
    let original = sealed(&key, true, 7);
    let disabled = sealed(&key, false, 8);
    assert_eq!(original.require_restriction_of(&original), Ok(()));
    assert_eq!(
        disabled.require_restriction_of(&original),
        Err("authorization_key_required")
    );
    assert_eq!(
        original.require_restriction_with_key(&original, &key, &BINDING),
        Ok(())
    );
    assert_eq!(
        disabled.require_restriction_with_key(&original, &key, &BINDING),
        Ok(())
    );
    let replay = sealed(&key, false, 7);
    assert_eq!(
        replay.require_restriction_with_key(&original, &key, &BINDING),
        Err("authorization_revision_invalid")
    );
    let expanded = sealed(&key, true, 9);
    assert_eq!(
        expanded.require_restriction_with_key(&disabled, &key, &BINDING),
        Err("authorization_update_not_restrictive")
    );
    assert_eq!(
        original.require_restriction_with_key(&disabled, &key, &BINDING),
        Err("authorization_revision_invalid")
    );
    assert_eq!(
        public_policy(false).require_restriction_with_key(&disabled, &key, &BINDING),
        Err("authorization_update_not_restrictive")
    );
    assert_eq!(
        original.require_restriction_with_key(&public_policy(true), &key, &BINDING),
        Ok(())
    );
    assert_eq!(
        original.require_restriction_with_key(&public_policy(false), &key, &BINDING),
        Err("authorization_update_not_restrictive")
    );
    assert_eq!(
        key.seal(&original, &BINDING, 10),
        Err("invalid_authorization_policy")
    );
    assert_eq!(
        key.seal(&public_policy(true), &BINDING, 0),
        Err("authorization_revision_invalid")
    );
}

#[test]
fn fixed_size_and_fresh_salt_cover_empty_full_and_repeated_candidates_across_key_owners() {
    let key = key();
    let empty = AuthorizationPolicy::from_value(json!([])).unwrap();
    let capabilities = json!([
        "host.echo",
        "host.status",
        "host.app.handle",
        "host.event.subscribe",
        "host.event.read",
        "host.app.invoke",
        "host.record.read",
        "host.record.write",
    ]);
    let full = AuthorizationPolicy::from_value(json!([
        {"id":format!("a.{}", "b".repeat(94)),"packageHash":"1".repeat(64),"capabilities":capabilities},
        {"id":format!("c.{}", "d".repeat(94)),"packageHash":"2".repeat(64),"capabilities":capabilities},
    ]))
    .unwrap();
    let media = AuthorizationPolicy::from_value(json!([{
        "id":"dev.test.media", "packageHash":"3".repeat(64),
        "capabilities":["host.app.handle", "host.storage.read", "host.storage.write", "host.media.decode"]
    }])).unwrap();
    assert_eq!(encode_capability(Capability::MediaDecode), Ok(10));
    for plaintext in [&empty, &full, &media, &public_policy(true)] {
        let first = key.seal(plaintext, &BINDING, 1).unwrap();
        let second = key.seal(plaintext, &BINDING, 1).unwrap();
        assert_eq!(first.len(), ENVELOPE_BYTES * 2);
        assert_eq!(second.len(), first.len());
        assert_ne!(first, second);
        let first = AuthorizationPolicy::from_value(json!({"sealed":first})).unwrap();
        assert_eq!(&key.open(&first, &BINDING).unwrap(), plaintext);
        // Reconstructing an externally provisioned owner can authenticate prior
        // ciphertext but creates independently salted future candidates.
        let next_owner = AuthorizationKey::new(Zeroizing::new([0x73; 32]));
        assert_eq!(&next_owner.open(&first, &BINDING).unwrap(), plaintext);
    }
}

fn authenticate_bytes(
    key: &AuthorizationKey,
    bytes: &[u8; PLAINTEXT_BYTES],
) -> AuthorizationPolicy {
    // Only tests construct authenticated malformed plaintext. Production seal
    // accepts a validated policy and writes the sole canonical binary encoding.
    let mut bytes = Zeroizing::new(*bytes);
    let mut envelope = [0; ENVELOPE_BYTES];
    key.seal_payload(DOMAIN, &BINDING, &mut *bytes, &mut envelope)
        .unwrap();
    AuthorizationPolicy {
        mode: PolicyMode::Sealed(Box::new(envelope)),
    }
}

#[test]
fn authenticated_noncanonical_binary_is_rejected_without_partial_metadata() {
    let key = key();
    let valid = encode_policy(&public_policy(true), 1).unwrap();
    let id_bytes = usize::from(valid[10]);
    let capability = 11 + id_bytes + 32 + 1;
    let mut invalid = Vec::new();
    for (offset, value) in [
        (0, 2),
        (9, 3),
        (10, 129),
        (11, 0xff),
        (capability - 1, 9),
        (capability, 255),
        (PLAINTEXT_BYTES - 1, 1),
    ] {
        let mut changed = *valid;
        changed[offset] = value;
        invalid.push(changed);
    }
    let mut duplicated_capability = *valid;
    duplicated_capability[capability - 1] = 2;
    duplicated_capability[capability + 1] = duplicated_capability[capability];
    invalid.push(duplicated_capability);
    for invalid in invalid {
        assert_eq!(
            key.open(&authenticate_bytes(&key, &invalid), &BINDING),
            Err("invalid_authorization_policy")
        );
    }
    let mut zero_revision = *valid;
    zero_revision[1..9].fill(0);
    assert_eq!(
        key.open(&authenticate_bytes(&key, &zero_revision), &BINDING),
        Err("authorization_revision_invalid")
    );
    assert_eq!(
        key.open(&authenticate_bytes(&key, &valid), &BINDING),
        Ok(public_policy(true))
    );
}

#[test]
fn sealed_json_rejects_unknown_fields_lengths_and_noncanonical_hex_then_recovers() {
    let key = key();
    let encoded = key.seal(&public_policy(true), &BINDING, 1).unwrap();
    for value in [
        json!({"sealed":null}),
        json!({"sealed":1}),
        json!({"sealed":encoded,"revision":1}),
        json!({"sealed":encoded.to_uppercase()}),
        json!({"sealed":&encoded[..encoded.len()-2]}),
        json!({"sealed":format!("{encoded}00")}),
        json!({"encrypted":encoded}),
    ] {
        assert_eq!(
            AuthorizationPolicy::from_value(value),
            Err("invalid_authorization_policy")
        );
    }
    let value: Value = json!({"sealed":encoded});
    let parsed = AuthorizationPolicy::from_value(value).unwrap();
    assert!(parsed.is_sealed());
    assert_eq!(key.open(&parsed, &BINDING), Ok(public_policy(true)));
    assert!(parse_hex::<ENVELOPE_BYTES>(&encoded).is_some());
}

#[test]
fn independent_openssl_vector_opens_exact_policy_without_using_production_sealer() {
    let vector: Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/sealed-authorization-vector.json"
    ))
    .unwrap();
    // Public synthetic known input, generated by Node's OpenSSL implementation.
    let key = AuthorizationKey::new(Zeroizing::new(
        parse_hex(vector["masterHex"].as_str().unwrap()).unwrap(),
    ));
    let binding = parse_hex(vector["bindingHex"].as_str().unwrap()).unwrap();
    let sealed = AuthorizationPolicy::from_value(json!({"sealed":vector["sealed"]})).unwrap();
    let expected = AuthorizationPolicy::from_value(json!([{
        "id":"dev.synthetic.application",
        "packageHash":"11".repeat(32),
        "capabilities":["host.app.handle"],
    }]))
    .unwrap();
    assert_eq!(key.open_revision(&sealed, &binding), Ok((expected, 7)));
}
