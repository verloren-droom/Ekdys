use super::*;
use crate::{encoding::encode_hex, test_support::package};
use serde_json::json;

const MANIFEST: &str = include_str!("../../../../../tests/fixtures/plugins/chat-ts/plugin.json");
const SOURCE: &str = include_str!("../../../../../tests/fixtures/plugins/chat-ts/plugin.js");

fn rule(package: &Package, capabilities: &[Capability]) -> Value {
    json!({"id":package.manifest().name,"packageHash":encode_hex(package.sha256()),"capabilities":capabilities})
}

#[test]
fn admitted_client_peer_package_cannot_enter_server_policy_or_execution_roles() {
    use crate::engine::PreparedPlugins;
    let peer = || {
        ekdys_package::Package::from_parts(
            include_str!("../../../../../tests/fixtures/plugins/peer-ts/plugin.json"),
            include_str!("../../../../../tests/fixtures/plugins/peer-ts/plugin.js").into(),
        )
        .unwrap()
    };
    let policy = || AuthorizationPolicy::from_value(json!([])).unwrap();
    assert_eq!(
        policy().allowed_capabilities(&peer()),
        Err("authorization_target_invalid")
    );
    assert_eq!(
        PreparedPlugins::new(peer(), None, policy()).err(),
        Some("invalid_application_package")
    );
    assert_eq!(
        PreparedPlugins::new(package(MANIFEST, SOURCE), Some(peer()), policy()).err(),
        Some("invalid_extension_package")
    );
    assert!(PreparedPlugins::new(package(MANIFEST, SOURCE), None, policy()).is_ok());
}

#[test]
fn exact_artifact_binds_declared_capabilities_and_absence_explicitly_denies_all() {
    let original = package(MANIFEST, SOURCE);
    let value = json!([rule(&original, &[Capability::AppHandle])]);
    let policy = AuthorizationPolicy::from_value(value).unwrap();
    assert_eq!(
        policy.allowed_capabilities(&original),
        Ok(&[Capability::AppHandle][..])
    );

    let changed_source = package(MANIFEST, &format!("{SOURCE}\n"));
    assert_eq!(
        policy.allowed_capabilities(&changed_source),
        Err("authorization_package_mismatch")
    );
    let mut changed_manifest: Value = serde_json::from_str(MANIFEST).unwrap();
    changed_manifest["permissions"][0]["purpose"] = json!("Another explicit purpose");
    let changed_purpose = package(&changed_manifest.to_string(), SOURCE);
    assert_eq!(
        policy.allowed_capabilities(&changed_purpose),
        Err("authorization_package_mismatch")
    );

    let undeclared =
        AuthorizationPolicy::from_value(json!([rule(&original, &[Capability::StorageRead])]))
            .unwrap();
    assert_eq!(
        undeclared.allowed_capabilities(&original),
        Err("authorization_capability_undeclared")
    );
    for value in [json!([]), json!([rule(&original, &[])])] {
        let denied = AuthorizationPolicy::from_value(value).unwrap();
        assert_eq!(denied.allowed_capabilities(&original), Ok(&[][..]));
    }
}

#[test]
fn strict_policy_shape_and_capacity_reject_ambiguous_entries_before_legal_recovery() {
    let artifact = package(MANIFEST, SOURCE);
    let valid = rule(&artifact, &[Capability::AppHandle]);
    let mut invalid = vec![
        json!([rule(&artifact, &[Capability::ClipboardRead])]),
        json!([rule(&artifact, &[Capability::ClipboardWrite])]),
        json!([rule(&artifact, &[Capability::PeerConnect])]),
        json!([rule(&artifact, &[Capability::PeerListen])]),
        Value::Null,
        json!({}),
        json!([valid.clone(), valid.clone()]),
        json!([valid.clone(), valid.clone(), valid.clone()]),
    ];
    for field in ["id", "packageHash", "capabilities"] {
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove(field);
        invalid.push(json!([missing]));
    }
    for (field, values) in [
        (
            "id",
            vec![
                json!(""),
                json!("dev"),
                json!("Dev.example"),
                json!("dev.ex ample"),
                json!("d".repeat(97)),
                json!(1),
            ],
        ),
        (
            "packageHash",
            vec![
                json!("a".repeat(63)),
                json!("a".repeat(65)),
                json!("A".repeat(64)),
                json!(null),
                json!(1),
            ],
        ),
        (
            "capabilities",
            vec![
                json!(null),
                json!("host.app.handle"),
                json!(["host.unknown"]),
                json!([{"host.app.handle":null}]),
                json!(["host.app.handle", "host.app.handle"]),
                json!([
                    "host.echo",
                    "host.status",
                    "host.app.handle",
                    "host.event.subscribe",
                    "host.event.read",
                    "host.app.invoke",
                    "host.record.read",
                    "host.record.write",
                    "host.storage.read"
                ]),
            ],
        ),
    ] {
        for value in values {
            let mut changed = valid.clone();
            changed[field] = value;
            invalid.push(json!([changed]));
        }
    }
    let mut extra = valid.clone();
    extra["scope"] = json!("*");
    invalid.push(json!([extra]));
    let mut duplicate_hash = valid.clone();
    duplicate_hash["id"] = json!("dev.example.other");
    invalid.push(json!([valid.clone(), duplicate_hash]));
    let mut duplicate_id = valid.clone();
    duplicate_id["packageHash"] = json!("1".repeat(64));
    invalid.push(json!([valid.clone(), duplicate_id]));
    for value in invalid {
        assert_eq!(
            AuthorizationPolicy::from_value(value),
            Err("invalid_authorization_policy")
        );
        let recovered = AuthorizationPolicy::from_value(json!([valid.clone()])).unwrap();
        assert_eq!(
            recovered.allowed_capabilities(&artifact),
            Ok(&[Capability::AppHandle][..])
        );
    }
}

#[test]
fn publication_ceiling_only_removes_allowances_and_cannot_rebind_or_restore_packages() {
    let artifact = package(MANIFEST, SOURCE);
    let original_value = json!([rule(&artifact, &[Capability::AppHandle])]);
    let original = AuthorizationPolicy::from_value(original_value.clone()).unwrap();
    let disabled = AuthorizationPolicy::from_value(json!([rule(&artifact, &[])])).unwrap();
    let absent = AuthorizationPolicy::from_value(json!([])).unwrap();
    assert_eq!(original.require_restriction_of(&original), Ok(()));
    assert_eq!(disabled.require_restriction_of(&original), Ok(()));
    assert_eq!(absent.require_restriction_of(&original), Ok(()));
    assert_eq!(
        original.require_restriction_of(&disabled),
        Err("authorization_update_not_restrictive")
    );
    assert_eq!(
        original.require_restriction_of(&absent),
        Err("authorization_update_not_restrictive")
    );
    let mut rebind = original_value;
    rebind[0]["packageHash"] = json!("1".repeat(64));
    rebind[0]["capabilities"] = json!([]);
    assert_eq!(
        AuthorizationPolicy::from_value(rebind)
            .unwrap()
            .require_restriction_of(&original),
        Err("authorization_update_not_restrictive")
    );
}
