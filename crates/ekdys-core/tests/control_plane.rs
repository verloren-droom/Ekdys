use ekdys_core::{
    Capability, Consent, Host, HostError, Manifest, PluginState, parse_json, validate_json,
};
use std::time::Duration;

const MANIFEST: &str = include_str!("../../../tests/fixtures/plugins/probe-js/plugin.json");
const TTL: Duration = Duration::from_secs(30);

fn installed() -> (Host, String) {
    let manifest = Manifest::parse(MANIFEST).unwrap();
    let id = manifest.name.clone();
    let mut host = Host::new().unwrap();
    host.install(manifest).unwrap();
    (host, id)
}
fn enabled() -> (Host, String) {
    let (mut host, id) = installed();
    host.decide(&id, Capability::Echo, Consent::Allow, TTL)
        .unwrap();
    host.enable(&id).unwrap();
    (host, id)
}

#[test]
fn retained_lease_checks_share_commit_validation_without_consuming_the_ticket() {
    let (mut host, id) = enabled();
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    host.validate_call(&id, &ticket, Capability::Echo).unwrap();
    host.validate_call(&id, &ticket, Capability::Echo).unwrap();
    assert_eq!(
        host.validate_call(&id, &ticket, Capability::Status),
        Err(HostError::CapabilityChanged)
    );
    let (other, _) = enabled();
    assert_eq!(
        other.validate_call(&id, &ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    host.disable(&id).unwrap();
    assert_eq!(
        host.validate_call(&id, &ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    assert_eq!(
        host.finish_call(&id, ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
}

#[test]
fn authorization_lock_requires_each_plugin_to_receive_new_approval_and_activation() {
    let application = Manifest::parse(MANIFEST).unwrap();
    let mut storage = application.clone();
    storage.name = "dev.ekdys.storage".into();
    for (permission, capability) in storage
        .permissions
        .iter_mut()
        .zip([Capability::StorageWrite, Capability::StorageRead])
    {
        permission.capability = capability;
        permission.required = false;
    }
    let mut removed = application.clone();
    removed.name = "dev.ekdys.removed".into();
    let mut host = Host::new().unwrap();
    for manifest in [&application, &storage, &removed] {
        host.install(manifest.clone()).unwrap();
        for permission in &manifest.permissions {
            host.decide(&manifest.name, permission.capability, Consent::Allow, TTL)
                .unwrap();
        }
        host.enable(&manifest.name).unwrap();
    }
    for (id, capability) in [
        (&application.name, Capability::Echo),
        (&storage.name, Capability::StorageWrite),
    ] {
        let completed = host.begin_call(id, capability).unwrap();
        host.finish_call(id, completed, capability).unwrap();
    }
    let pending: Vec<_> = [
        (&application.name, Capability::Echo),
        (&application.name, Capability::Status),
        (&storage.name, Capability::StorageWrite),
        (&storage.name, Capability::StorageRead),
        (&removed.name, Capability::Echo),
    ]
    .into_iter()
    .map(|(id, capability)| (id, capability, host.begin_call(id, capability).unwrap()))
    .collect();
    let application_generation = host.status(&application.name).unwrap().generation;
    let storage_generation = host.status(&storage.name).unwrap().generation;
    let committing = host
        .begin_call(&application.name, Capability::Echo)
        .unwrap();

    host.lock_authorization();
    assert!(host.authorization_locked());
    assert_eq!(
        host.finish_call(&application.name, committing, Capability::Echo),
        Err(HostError::AuthorizationLocked)
    );
    for (id, capability, ticket) in &pending {
        assert_eq!(host.status(id).unwrap().state, PluginState::Disabled);
        assert_eq!(
            host.check_call(id, *capability),
            Err(HostError::AuthorizationLocked)
        );
        assert!(matches!(
            host.begin_call(id, *capability),
            Err(HostError::AuthorizationLocked)
        ));
        assert_eq!(
            host.validate_call(id, ticket, *capability),
            Err(HostError::AuthorizationLocked)
        );
        assert_eq!(
            host.decide(id, *capability, Consent::Allow, TTL),
            Err(HostError::AuthorizationLocked)
        );
        assert_eq!(host.enable(id), Err(HostError::AuthorizationLocked));
    }
    assert_eq!(
        host.decide("dev.ekdys.missing", Capability::Echo, Consent::Allow, TTL),
        Err(HostError::Missing)
    );
    assert_eq!(host.enable("dev.ekdys.missing"), Err(HostError::Missing));
    assert_eq!(
        host.check_call("dev.ekdys.missing", Capability::Echo),
        Err(HostError::Missing)
    );
    assert_eq!(
        host.decide(
            &application.name,
            Capability::EventRead,
            Consent::Allow,
            TTL
        ),
        Err(HostError::Undeclared)
    );
    assert_eq!(
        host.decide(
            &application.name,
            Capability::Echo,
            Consent::Allow,
            Duration::ZERO
        ),
        Err(HostError::InvalidLifetime)
    );
    assert_eq!(
        host.validate_call(&storage.name, &pending[0].2, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    assert_eq!(
        host.validate_call(&application.name, &pending[0].2, Capability::Status),
        Err(HostError::CapabilityChanged)
    );
    // The trusted owner can still deny, stop and remove a plugin while all
    // protected execution is suspended. These commands cannot add approval.
    host.decide(
        &removed.name,
        Capability::Status,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    host.disable(&removed.name).unwrap();
    host.uninstall(&removed.name).unwrap();
    assert_eq!(host.plugin_count(), 2);

    host.unlock_authorization().unwrap();
    assert!(!host.authorization_locked());
    assert_eq!(
        host.check_call(&application.name, Capability::Echo),
        Err(HostError::Disabled)
    );
    assert_eq!(
        host.enable(&application.name),
        Err(HostError::PermissionDenied)
    );
    host.decide(&application.name, Capability::Echo, Consent::Allow, TTL)
        .unwrap();
    assert_eq!(
        host.status(&application.name).unwrap().state,
        PluginState::Disabled
    );
    host.enable(&application.name).unwrap();
    assert_ne!(
        host.status(&application.name).unwrap().generation,
        application_generation
    );
    assert_eq!(
        host.check_call(&application.name, Capability::Status),
        Err(HostError::PermissionDenied)
    );

    // A plugin with no required permissions still needs explicit activation;
    // activation gets a new generation without restoring optional grants.
    assert_eq!(
        host.status(&storage.name).unwrap().state,
        PluginState::Disabled
    );
    host.enable(&storage.name).unwrap();
    assert_ne!(
        host.status(&storage.name).unwrap().generation,
        storage_generation
    );
    assert_eq!(
        host.check_call(&storage.name, Capability::StorageWrite),
        Err(HostError::PermissionDenied)
    );
    host.decide(&storage.name, Capability::StorageWrite, Consent::Allow, TTL)
        .unwrap();
    assert_eq!(
        host.check_call(&storage.name, Capability::StorageRead),
        Err(HostError::PermissionDenied)
    );

    for (id, capability, ticket) in pending {
        assert_eq!(
            host.validate_call(id, &ticket, capability),
            Err(HostError::StaleTicket)
        );
        assert_eq!(
            host.finish_call(id, ticket, capability),
            Err(HostError::StaleTicket)
        );
    }
    for (id, capability) in [
        (&application.name, Capability::Echo),
        (&storage.name, Capability::StorageWrite),
    ] {
        let fresh = host.begin_call(id, capability).unwrap();
        host.finish_call(id, fresh, capability).unwrap();
        host.uninstall(id).unwrap();
    }
    assert_eq!(host.plugin_count(), 0);
}

#[test]
fn repeated_lifecycle_churn_rejects_old_work_and_never_inherits_grants() {
    let manifest = Manifest::parse(MANIFEST).unwrap();
    let id = &manifest.name;
    let mut host = Host::new().unwrap();
    for _ in 0..1024 {
        host.install(manifest.clone()).unwrap();
        assert_eq!(host.enable(id), Err(HostError::PermissionDenied));
        host.decide(id, Capability::Echo, Consent::Allow, TTL)
            .unwrap();
        host.enable(id).unwrap();
        let pending: Vec<_> = (0..8)
            .map(|_| host.begin_call(id, Capability::Echo).unwrap())
            .collect();
        host.disable(id).unwrap();
        for ticket in pending {
            assert_eq!(
                host.finish_call(id, ticket, Capability::Echo),
                Err(HostError::StaleTicket)
            );
        }
        host.enable(id).unwrap();
        let revoked = host.begin_call(id, Capability::Echo).unwrap();
        host.decide(id, Capability::Echo, Consent::Deny, Duration::ZERO)
            .unwrap();
        assert_eq!(
            host.finish_call(id, revoked, Capability::Echo),
            Err(HostError::StaleTicket)
        );
        host.decide(id, Capability::Echo, Consent::Allow, TTL)
            .unwrap();
        host.enable(id).unwrap();
        let uninstalled = host.begin_call(id, Capability::Echo).unwrap();
        host.uninstall(id).unwrap();
        assert_eq!(host.plugin_count(), 0);
        host.install(manifest.clone()).unwrap();
        assert_eq!(host.enable(id), Err(HostError::PermissionDenied));
        assert_eq!(
            host.finish_call(id, uninstalled, Capability::Echo),
            Err(HostError::StaleTicket)
        );
        host.uninstall(id).unwrap();
    }
    assert_eq!(host.plugin_count(), 0);
}

#[test]
fn shared_manifest_fixtures_match_rust() {
    let cases: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/plugin-manifests.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let result = Manifest::parse(&case["manifest"].to_string());
        assert_eq!(
            result.is_ok(),
            case["valid"].as_bool().unwrap(),
            "{}",
            case["name"]
        );
        if let Ok(manifest) = result {
            assert_eq!(
                serde_json::to_value(manifest.repository).unwrap(),
                case["manifest"]["repository"]
            );
            assert_eq!(
                manifest.author.as_deref(),
                case["manifest"]["author"].as_str()
            );
            assert_eq!(
                manifest.description.as_deref(),
                case["manifest"]["description"].as_str()
            );
        }
    }
}

#[test]
fn shared_raw_json_fixtures_preserve_validation_and_numbers() {
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/json-text.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let valid = case["valid"].as_bool().unwrap();
        match case["kind"].as_str().unwrap() {
            "payload" => {
                let result = parse_json(text);
                assert_eq!(result.is_ok(), valid, "{}", case["name"]);
                assert_eq!(validate_json(text).is_ok(), valid, "{}", case["name"]);
                assert_eq!(
                    ekdys_core::JsonTextRef::new(text).is_ok(),
                    valid,
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    ekdys_core::JsonText::new(text.to_owned()).is_ok(),
                    valid,
                    "{}",
                    case["name"]
                );
                if let Some(expected) = case.get("expected") {
                    assert_eq!(result.unwrap(), *expected, "{}", case["name"]);
                }
            }
            "manifest" => assert_eq!(Manifest::parse(text).is_ok(), valid, "{}", case["name"]),
            kind => panic!("unknown raw fixture kind: {kind}"),
        }
    }
}

#[test]
fn exact_byte_identifier_and_unicode_boundaries_are_enforced() {
    use ekdys_core::{MAX_JSON_BYTES, MAX_MANIFEST_BYTES};

    let text = format!(
        "{MANIFEST}{}",
        " ".repeat(MAX_MANIFEST_BYTES - MANIFEST.len())
    );
    assert!(Manifest::parse(&text).is_ok());
    assert!(Manifest::parse(&(text + " ")).is_err());

    let mut manifest = Manifest::parse(MANIFEST).unwrap();
    manifest.name = format!("dev.{}", "a".repeat(92));
    assert!(manifest.validate().is_ok());
    manifest.name.push('a');
    assert!(manifest.validate().is_err());
    manifest.name = "dev.ekdys.probe".into();
    manifest.permissions[0].purpose = "字".repeat(85) + "a";
    assert!(manifest.validate().is_ok());
    manifest.permissions[0].purpose.push('a');
    assert!(manifest.validate().is_err());

    let text = format!("\"{}\"", "a".repeat(MAX_JSON_BYTES - 2));
    assert!(parse_json(&text).is_ok());
    assert!(validate_json(&text).is_ok());
    let too_large = format!("\"{}\"", "a".repeat(MAX_JSON_BYTES - 1));
    assert!(parse_json(&too_large).is_err());
    assert!(validate_json(&too_large).is_err());
}

#[test]
fn manifest_rejects_raw_duplicates_bad_unicode_and_size() {
    for text in [
        MANIFEST.replace(
            "\"formatVersion\": 1",
            "\"formatVersion\": 1, \"formatVersion\": 1",
        ),
        MANIFEST.replace("\"name\":", "\"\\u006eame\":\"dev.ekdys.other\", \"name\":"),
        MANIFEST.replace(
            "\"scope\": \"self\"",
            "\"scope\":\"self\",\"scope\":\"self\"",
        ),
        " ".repeat(16_385),
    ] {
        assert!(Manifest::parse(&text).is_err());
    }
    let versions = MANIFEST
        .replace("\"formatVersion\": 1", "\"formatVersion\": 1.0")
        .replace("\"apiVersion\": 1", "\"apiVersion\": 1e0");
    assert!(Manifest::parse(&versions).is_ok());
    assert!(parse_json("\"\\ud800\"").is_err());
}

#[test]
fn bounded_json_rejects_unsafe_numbers_and_deep_containers() {
    for text in [
        "9007199254740992",
        "9007199254740992.0",
        "1e100",
        "1e400",
        "NaN",
    ] {
        assert!(parse_json(text).is_err(), "{text}");
        assert!(validate_json(text).is_err(), "{text}");
    }
    assert!(parse_json("9007199254740991").is_ok());
    assert!(parse_json("1.25").is_ok());
    assert!(parse_json(&format!("{}null{}", "[".repeat(32), "]".repeat(32))).is_ok());
    assert!(parse_json(&format!("{}null{}", "[".repeat(33), "]".repeat(33))).is_err());
    assert!(parse_json(&format!("\"{}\"", "字".repeat(22_000))).is_err());
}

#[test]
fn validation_traverses_discarded_values_and_recovers_after_late_rejection() {
    let values = "\"synthetic discarded string\",".repeat(1_000);
    let valid = format!("{{\"items\":[{values}null],\"child\":{{\"x\":1}},\"peer\":{{\"x\":2}}}}");
    for (text, expected) in [
        (valid.clone(), true),
        (format!("{valid} null"), false),
        (format!("[{values}{{\"x\":1,\"\\u0078\":2}}]"), false),
        // Both index representations compare decoded text in either order;
        // equality is not just byte equality of the original JSON spelling.
        (r#"{"\u0078":1,"x":2}"#.into(), false),
        (r#"{"\u0078":1,"\u0078":2}"#.into(), false),
        (r#"{"字":1,"\u5b57":2}"#.into(), false),
        (r#"{"\ud83d\ude00":1,"😀":2}"#.into(), false),
        (r#"{"":1,"\u0000":2,"\"":3,"\\":4}"#.into(), true),
        (r#"{"a":{"\u0078":1},"b":{"x":2}}"#.into(), true),
        (format!("[{values}9007199254740992]"), false),
        (format!("[{values}\"\\ud800\"]"), false),
        (format!("[{values}{{\"x\":{{\"x\":0,\"x\":1}}}}]"), false),
        (format!("{}null{}", "[".repeat(32), "]".repeat(32)), true),
        (format!("{}null{}", "[".repeat(33), "]".repeat(33)), false),
    ] {
        assert_eq!(validate_json(&text).is_ok(), expected);
        assert_eq!(parse_json(&text).is_ok(), expected);
        validate_json(&valid).unwrap();
    }
}

#[test]
fn empty_host_and_install_never_grant_or_execute() {
    assert_eq!(Host::new().unwrap().plugin_count(), 0);
    let (mut host, id) = installed();
    assert_eq!(host.status(&id).unwrap().state, PluginState::Installed);
    assert_eq!(host.enable(&id), Err(HostError::PermissionDenied));
    assert!(matches!(
        host.begin_call(&id, Capability::Echo),
        Err(HostError::Disabled)
    ));
    host.decide(&id, Capability::Echo, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert_eq!(host.enable(&id), Err(HostError::PermissionDenied));
}

#[test]
fn optional_denial_does_not_grant_it_or_block_required_capability() {
    let (mut host, id) = installed();
    host.decide(&id, Capability::Echo, Consent::Allow, TTL)
        .unwrap();
    host.decide(&id, Capability::Status, Consent::Deny, Duration::ZERO)
        .unwrap();
    host.enable(&id).unwrap();
    assert!(matches!(
        host.begin_call(&id, Capability::Status),
        Err(HostError::PermissionDenied)
    ));
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    host.finish_call(&id, ticket, Capability::Echo).unwrap();
}

#[test]
fn storage_access_requires_separate_current_grants_and_recovers_without_old_tickets() {
    let mut manifest = Manifest::parse(MANIFEST).unwrap();
    manifest.name = "dev.ekdys.storage".into();
    manifest.permissions = [
        Capability::RecordRead,
        Capability::RecordWrite,
        Capability::StorageRead,
        Capability::StorageWrite,
    ]
    .into_iter()
    .map(|capability| {
        let mut permission = manifest.permissions[0].clone();
        permission.capability = capability;
        permission.required = false;
        permission
    })
    .collect();
    let id = manifest.name.clone();
    let mut host = Host::new().unwrap();
    host.install(manifest).unwrap();
    for capability in [Capability::RecordRead, Capability::RecordWrite] {
        host.decide(&id, capability, Consent::Allow, TTL).unwrap();
    }
    host.enable(&id).unwrap();
    for capability in [Capability::RecordRead, Capability::RecordWrite] {
        let ticket = host.begin_call(&id, capability).unwrap();
        host.finish_call(&id, ticket, capability).unwrap();
    }
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        assert!(matches!(
            host.begin_call(&id, capability),
            Err(HostError::PermissionDenied)
        ));
    }

    host.decide(&id, Capability::StorageRead, Consent::Allow, TTL)
        .unwrap();
    let read = host.begin_call(&id, Capability::StorageRead).unwrap();
    host.finish_call(&id, read, Capability::StorageRead)
        .unwrap();
    assert!(matches!(
        host.begin_call(&id, Capability::StorageWrite),
        Err(HostError::PermissionDenied)
    ));
    let read = host.begin_call(&id, Capability::StorageRead).unwrap();
    assert_eq!(
        host.finish_call(&id, read, Capability::StorageWrite),
        Err(HostError::CapabilityChanged)
    );
    for (memory, storage) in [
        (Capability::RecordRead, Capability::StorageRead),
        (Capability::RecordWrite, Capability::StorageWrite),
    ] {
        let ticket = host.begin_call(&id, memory).unwrap();
        assert_eq!(
            host.finish_call(&id, ticket, storage),
            Err(HostError::CapabilityChanged)
        );
    }

    host.decide(&id, Capability::StorageWrite, Consent::Allow, TTL)
        .unwrap();
    let read = host.begin_call(&id, Capability::StorageRead).unwrap();
    let write = host.begin_call(&id, Capability::StorageWrite).unwrap();
    let retained = host.begin_call(&id, Capability::StorageWrite).unwrap();
    host.decide(&id, Capability::StorageWrite, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert_eq!(host.status(&id).unwrap().state, PluginState::Enabled);
    assert_eq!(
        host.finish_call(&id, read, Capability::StorageRead),
        Err(HostError::StaleTicket)
    );
    assert_eq!(
        host.finish_call(&id, write, Capability::StorageWrite),
        Err(HostError::StaleTicket)
    );
    let new_read = host.begin_call(&id, Capability::StorageRead).unwrap();
    host.finish_call(&id, new_read, Capability::StorageRead)
        .unwrap();
    assert!(matches!(
        host.begin_call(&id, Capability::StorageWrite),
        Err(HostError::PermissionDenied)
    ));

    host.decide(&id, Capability::StorageWrite, Consent::Allow, TTL)
        .unwrap();
    assert_eq!(
        host.finish_call(&id, retained, Capability::StorageWrite),
        Err(HostError::StaleTicket)
    );
    let fresh = host.begin_call(&id, Capability::StorageWrite).unwrap();
    host.finish_call(&id, fresh, Capability::StorageWrite)
        .unwrap();
    host.decide(&id, Capability::StorageRead, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert!(matches!(
        host.begin_call(&id, Capability::StorageRead),
        Err(HostError::PermissionDenied)
    ));
    let write_only = host.begin_call(&id, Capability::StorageWrite).unwrap();
    host.finish_call(&id, write_only, Capability::StorageWrite)
        .unwrap();
    host.decide(&id, Capability::StorageRead, Consent::Allow, TTL)
        .unwrap();
    let restored = host.begin_call(&id, Capability::StorageRead).unwrap();
    host.finish_call(&id, restored, Capability::StorageRead)
        .unwrap();
}

#[test]
fn undeclared_grants_and_programmatically_invalid_manifests_are_rejected() {
    let mut manifest = Manifest::parse(MANIFEST).unwrap();
    manifest
        .permissions
        .retain(|p| p.capability == Capability::Echo);
    let id = manifest.name.clone();
    let mut host = Host::new().unwrap();
    host.install(manifest.clone()).unwrap();
    assert_eq!(
        host.decide(&id, Capability::Status, Consent::Allow, TTL),
        Err(HostError::Undeclared)
    );
    host.decide(&id, Capability::Echo, Consent::Allow, TTL)
        .unwrap();
    host.enable(&id).unwrap();
    assert!(matches!(
        host.begin_call(&id, Capability::Status),
        Err(HostError::Undeclared)
    ));
    manifest.name = "invalid".into();
    assert_eq!(host.install(manifest), Err(HostError::InvalidManifest));
}

#[test]
fn final_action_cannot_change_the_authorized_capability() {
    let (mut host, id) = enabled();
    host.decide(&id, Capability::Status, Consent::Allow, TTL)
        .unwrap();
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    assert_eq!(
        host.finish_call(&id, ticket, Capability::Status),
        Err(HostError::CapabilityChanged)
    );
}

#[test]
fn revocation_invalidates_in_flight_results_and_required_revocation_disables() {
    let (mut host, id) = enabled();
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    host.decide(&id, Capability::Echo, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert_eq!(
        host.finish_call(&id, ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    assert_eq!(host.status(&id).unwrap().state, PluginState::Disabled);
    assert_eq!(host.enable(&id), Err(HostError::PermissionDenied));
}

#[test]
fn optional_revocation_invalidates_tickets_while_other_calls_remain_usable() {
    let (mut host, id) = enabled();
    host.decide(&id, Capability::Status, Consent::Allow, TTL)
        .unwrap();
    let ticket = host.begin_call(&id, Capability::Status).unwrap();
    host.decide(&id, Capability::Status, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert_eq!(
        host.finish_call(&id, ticket, Capability::Status),
        Err(HostError::StaleTicket)
    );
    assert_eq!(host.status(&id).unwrap().state, PluginState::Enabled);
    assert!(host.begin_call(&id, Capability::Echo).is_ok());
}

#[test]
fn disable_reenable_and_uninstall_reinstall_never_resurrect_tickets() {
    let (mut host, id) = enabled();
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    host.disable(&id).unwrap();
    host.enable(&id).unwrap();
    assert_eq!(
        host.finish_call(&id, ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    host.uninstall(&id).unwrap();
    host.install(Manifest::parse(MANIFEST).unwrap()).unwrap();
    assert_eq!(host.enable(&id), Err(HostError::PermissionDenied));
    host.decide(&id, Capability::Echo, Consent::Allow, TTL)
        .unwrap();
    host.enable(&id).unwrap();
    assert_eq!(
        host.finish_call(&id, ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
}

#[test]
fn tickets_cannot_cross_hosts_or_plugins() {
    let (mut host, id) = enabled();
    let mut second = Manifest::parse(MANIFEST).unwrap();
    second.name = "dev.ekdys.second".into();
    host.install(second).unwrap();
    host.decide("dev.ekdys.second", Capability::Echo, Consent::Allow, TTL)
        .unwrap();
    host.enable("dev.ekdys.second").unwrap();
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    assert_eq!(
        host.finish_call("dev.ekdys.second", ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    let (other, _) = enabled();
    assert_eq!(
        other.finish_call(&id, ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
}

#[test]
fn conflicts_and_invalid_grant_lifetime_preserve_existing_state() {
    let (mut host, id) = enabled();
    assert_eq!(
        host.install(Manifest::parse(MANIFEST).unwrap()),
        Err(HostError::Conflict)
    );
    let ticket = host.begin_call(&id, Capability::Echo).unwrap();
    for ttl in [
        Duration::ZERO,
        Duration::from_secs(3600) + Duration::from_nanos(1),
        Duration::MAX,
    ] {
        assert_eq!(
            host.decide(&id, Capability::Echo, Consent::Allow, ttl),
            Err(HostError::InvalidLifetime)
        );
    }
    host.finish_call(&id, ticket, Capability::Echo).unwrap();
}

#[test]
fn optional_plugin_budget_is_shared_by_install_paths_and_released_on_uninstall() {
    let first = Manifest::parse(MANIFEST).unwrap();
    let mut second = first.clone();
    second.name = "dev.ekdys.second".into();
    let mut blocked = Host::with_plugin_limit(0).unwrap();
    assert_eq!(blocked.install(first.clone()), Err(HostError::Capacity));
    assert_eq!(blocked.plugin_count(), 0);
    assert_eq!(HostError::Capacity.code(), "plugin_limit");

    let mut host = Host::with_plugin_limit(1).unwrap();
    host.install(first.clone()).unwrap();
    let id = &first.name;
    host.decide(id, Capability::Echo, Consent::Allow, TTL)
        .unwrap();
    host.enable(id).unwrap();
    let ticket = host.begin_call(id, Capability::Echo).unwrap();
    let generation = host.status(id).unwrap().generation;
    assert_eq!(host.install(first.clone()), Err(HostError::Conflict));
    assert_eq!(
        host.install_widget(second.clone()),
        Err(HostError::Capacity)
    );
    assert_eq!(host.plugin_count(), 1);
    host.finish_call(id, ticket, Capability::Echo).unwrap();
    host.uninstall(id).unwrap();
    host.install_widget(second.clone()).unwrap();
    assert_eq!(
        host.status(&second.name).unwrap().generation,
        generation + 1
    );
    assert_eq!(host.install(first), Err(HostError::Capacity));
}
