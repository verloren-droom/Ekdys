use super::*;

mod contributions;
mod dependencies;
mod policy;

const MANIFEST: &str = include_str!("../../../../tests/fixtures/plugins/probe-js/plugin.json");

#[test]
fn expiry_is_checked_at_result_commit_without_sleep_or_a_new_generation() {
    for capability in [
        Capability::Echo,
        Capability::MediaDecode,
        Capability::RecordRead,
        Capability::RecordWrite,
        Capability::StorageRead,
        Capability::StorageWrite,
    ] {
        let mut manifest = Manifest::parse(MANIFEST).unwrap();
        manifest.permissions[0].capability = capability;
        let id = manifest.name.clone();
        let mut host = Host::new().unwrap();
        host.install(manifest).unwrap();
        host.decide(&id, capability, Consent::Allow, MAX_GRANT)
            .unwrap();
        host.enable(&id).unwrap();
        let ticket = host.begin_call(&id, capability).unwrap();
        let retained = host.begin_call(&id, capability).unwrap();
        let generation = host.status(&id).unwrap().generation;
        let next_generation = host.next_generation;
        let expires = host.plugins[&id].grants[&capability].expires;
        for _ in 0..3 {
            assert_eq!(host.check_call(&id, capability), Ok(()));
            assert_eq!(host.status(&id).unwrap().generation, generation);
            assert_eq!(host.next_generation, next_generation);
            assert_eq!(host.plugins[&id].grants[&capability].expires, expires);
        }
        // Model elapsed monotonic time directly, without a short grant that
        // could expire while a loaded machine is still preparing the test.
        host.plugins
            .get_mut(&id)
            .unwrap()
            .grants
            .get_mut(&capability)
            .unwrap()
            .expires = Instant::now();
        assert_eq!(host.status(&id).unwrap().generation, generation);
        assert_eq!(
            host.check_call(&id, capability),
            Err(HostError::PermissionDenied)
        );
        assert_eq!(
            host.finish_call(&id, ticket, capability),
            Err(HostError::PermissionDenied)
        );
        assert!(matches!(
            host.begin_call(&id, capability),
            Err(HostError::PermissionDenied)
        ));

        host.decide(&id, capability, Consent::Allow, MAX_GRANT)
            .unwrap();
        assert_eq!(host.check_call(&id, capability), Ok(()));
        assert_eq!(
            host.validate_call(&id, &retained, capability),
            Err(HostError::StaleTicket)
        );
        host.disable(&id).unwrap();
        let disabled_generation = host.status(&id).unwrap().generation;
        assert_eq!(host.check_call(&id, capability), Err(HostError::Disabled));
        assert_eq!(host.status(&id).unwrap().state, PluginState::Disabled);
        assert_eq!(host.status(&id).unwrap().generation, disabled_generation);
        host.enable(&id).unwrap();
        assert_eq!(host.check_call(&id, capability), Ok(()));
        assert_eq!(
            host.finish_call(&id, retained, capability),
            Err(HostError::StaleTicket)
        );
        let fresh = host.begin_call(&id, capability).unwrap();
        host.finish_call(&id, fresh, capability).unwrap();
    }
}

fn access_manifest(capability: Capability, required: bool) -> Manifest {
    let mut manifest = Manifest::parse(MANIFEST).unwrap();
    manifest.permissions.truncate(1);
    manifest.permissions[0].capability = capability;
    manifest.permissions[0].required = required;
    manifest
}

fn authorize(host: &mut Host, id: &str, capability: Capability) {
    host.decide(id, capability, Consent::Allow, MAX_GRANT)
        .unwrap();
    host.enable(id).unwrap();
}

#[test]
fn authorization_lock_clears_inactive_grants_without_spending_generations() {
    let mut host = Host::new().unwrap();
    assert!(!host.authorization_locked());
    let mut targets = Vec::new();
    for (id, state) in [
        ("dev.ekdys.installed", PluginState::Installed),
        ("dev.ekdys.disabled", PluginState::Disabled),
        ("dev.ekdys.enabled", PluginState::Enabled),
    ] {
        let mut manifest = Manifest::parse(MANIFEST).unwrap();
        manifest.name = id.into();
        host.install(manifest).unwrap();
        for capability in [Capability::Echo, Capability::Status] {
            host.decide(id, capability, Consent::Allow, MAX_GRANT)
                .unwrap();
        }
        if state != PluginState::Installed {
            host.enable(id).unwrap();
        }
        if state == PluginState::Disabled {
            host.disable(id).unwrap();
        }
        targets.push((id, state, host.status(id).unwrap().generation));
    }
    let ticket = host
        .begin_call("dev.ekdys.enabled", Capability::Echo)
        .unwrap();
    let next_generation = host.next_generation;

    for _ in 0..3 {
        host.lock_authorization();
        assert!(host.authorization_locked());
        assert_eq!(host.next_generation, next_generation);
        for (id, previous_state, generation) in &targets {
            let status = host.status(id).unwrap();
            assert_eq!(status.generation, *generation);
            assert_eq!(
                status.state,
                if *previous_state == PluginState::Enabled {
                    PluginState::Disabled
                } else {
                    *previous_state
                }
            );
            assert!(host.plugins[*id].grants.is_empty());
            assert_eq!(
                host.check_call(id, Capability::Echo),
                Err(HostError::AuthorizationLocked)
            );
        }
        assert_eq!(
            host.validate_call("dev.ekdys.enabled", &ticket, Capability::Echo),
            Err(HostError::AuthorizationLocked)
        );
    }

    for _ in 0..2 {
        host.unlock_authorization().unwrap();
        assert!(!host.authorization_locked());
        assert_eq!(host.next_generation, next_generation);
        for (id, _, _) in &targets {
            assert_eq!(host.enable(id), Err(HostError::PermissionDenied));
        }
    }
    assert_eq!(host.next_generation, next_generation);
}

#[test]
fn authorization_lock_remains_available_after_generation_exhaustion() {
    let manifest = access_manifest(Capability::StorageWrite, true);
    let id = manifest.name.clone();
    let mut host = Host::new().unwrap();
    host.install(manifest.clone()).unwrap();
    authorize(&mut host, &id, Capability::StorageWrite);
    let pending = host.begin_call(&id, Capability::StorageWrite).unwrap();
    host.next_generation = Some(u64::MAX);
    assert_eq!(host.disable(&id), Err(HostError::Exhausted));
    assert_eq!(host.status(&id).unwrap().state, PluginState::Enabled);
    assert!(!host.plugins[&id].grants.is_empty());
    let generation = host.status(&id).unwrap().generation;

    for _ in 0..3 {
        host.lock_authorization();
        assert!(host.authorization_locked());
        assert_eq!(host.next_generation, None);
        assert!(host.plugins[&id].grants.is_empty());
        let status = host.status(&id).unwrap();
        assert_eq!(status.state, PluginState::Disabled);
        assert_eq!(status.generation, generation);
        assert_eq!(
            host.validate_call(&id, &pending, Capability::StorageWrite),
            Err(HostError::AuthorizationLocked)
        );
        assert_eq!(host.unlock_authorization(), Err(HostError::Exhausted));
        assert!(host.authorization_locked());
        assert_eq!(
            host.decide(&id, Capability::StorageWrite, Consent::Allow, MAX_GRANT),
            Err(HostError::AuthorizationLocked)
        );
        assert_eq!(host.enable(&id), Err(HostError::AuthorizationLocked));
    }
    assert_eq!(
        host.decide(&id, Capability::StorageWrite, Consent::Deny, Duration::ZERO),
        Err(HostError::Exhausted)
    );
    assert_eq!(host.disable(&id), Err(HostError::Exhausted));
    host.uninstall(&id).unwrap();
    assert_eq!(host.plugin_count(), 0);
    assert_eq!(
        host.validate_call(&id, &pending, Capability::StorageWrite),
        Err(HostError::StaleTicket)
    );

    let mut recovered = Host::new().unwrap();
    recovered.install(manifest).unwrap();
    authorize(&mut recovered, &id, Capability::StorageWrite);
    assert_eq!(
        recovered.finish_call(&id, pending, Capability::StorageWrite),
        Err(HostError::StaleTicket)
    );
    let fresh = recovered.begin_call(&id, Capability::StorageWrite).unwrap();
    recovered
        .finish_call(&id, fresh, Capability::StorageWrite)
        .unwrap();
}

#[test]
fn exhausted_control_changes_block_new_and_pending_work_until_a_new_host_is_authorized() {
    for capability in [
        Capability::Echo,
        Capability::RecordRead,
        Capability::RecordWrite,
        Capability::StorageRead,
        Capability::StorageWrite,
    ] {
        for required in [false, true] {
            for change in ["deny", "disable"] {
                let manifest = access_manifest(capability, required);
                let id = manifest.name.clone();
                let mut other = manifest.clone();
                other.name = "dev.ekdys.other".into();
                let other_id = other.name.clone();
                let mut inactive = manifest.clone();
                inactive.name = "dev.ekdys.inactive".into();
                let inactive_id = inactive.name.clone();
                let mut host = Host::new().unwrap();
                host.install(manifest.clone()).unwrap();
                host.install(other).unwrap();
                host.install(inactive).unwrap();
                authorize(&mut host, &id, capability);
                authorize(&mut host, &other_id, capability);
                let old = host.begin_call(&id, capability).unwrap();
                let other_before_renewal = host.begin_call(&other_id, capability).unwrap();

                // Reach the final successful policy renewal without a large
                // number of operations. A successful renewal must remain usable.
                host.next_generation = Some(u64::MAX - 1);
                host.decide(&id, capability, Consent::Allow, MAX_GRANT)
                    .unwrap();
                assert_eq!(host.next_generation, Some(u64::MAX));
                let generation = host.status(&id).unwrap().generation;
                assert_eq!(generation, u64::MAX - 1);
                // Observation must leave the final generation available. It
                // cannot reserve a call that survives the next failed change.
                for _ in 0..3 {
                    assert_eq!(host.check_call(&id, capability), Ok(()));
                    assert_eq!(host.check_call(&other_id, capability), Ok(()));
                    assert_eq!(host.next_generation, Some(u64::MAX));
                    assert_eq!(host.status(&id).unwrap().generation, generation);
                }
                let completed = host.begin_call(&id, capability).unwrap();
                host.validate_call(&id, &completed, capability).unwrap();
                host.finish_call(&id, completed, capability).unwrap();
                host.finish_call(&other_id, other_before_renewal, capability)
                    .unwrap();
                let pending = host.begin_call(&id, capability).unwrap();
                let changed_direction = host.begin_call(&id, capability).unwrap();
                let removed = host.begin_call(&id, capability).unwrap();
                let other_pending = host.begin_call(&other_id, capability).unwrap();

                let failure = match change {
                    "deny" => host.decide(&id, capability, Consent::Deny, Duration::ZERO),
                    "disable" => host.disable(&id),
                    _ => unreachable!(),
                };
                assert_eq!(
                    failure,
                    Err(HostError::Exhausted),
                    "{capability:?}, required={required}, change={change}"
                );
                assert_eq!(host.next_generation, None);
                let status = host.status(&id).unwrap();
                assert_eq!(status.state, PluginState::Enabled);
                assert_eq!(status.generation, generation);

                for target in [&id, &other_id] {
                    assert_eq!(
                        host.check_call(target, capability),
                        Err(HostError::Exhausted)
                    );
                    assert!(matches!(
                        host.begin_call(target, capability),
                        Err(HostError::Exhausted)
                    ));
                }
                assert_eq!(
                    host.validate_call(&id, &pending, capability),
                    Err(HostError::Exhausted)
                );
                assert_eq!(
                    host.validate_call(&other_id, &other_pending, capability),
                    Err(HostError::Exhausted)
                );
                assert_eq!(
                    host.finish_call(&id, pending, capability),
                    Err(HostError::Exhausted)
                );
                assert_eq!(
                    host.finish_call(&other_id, other_pending, capability),
                    Err(HostError::Exhausted)
                );

                // Exhaustion must not conceal an earlier identity, ticket or
                // capability error, or change the existing lookup ordering.
                assert_eq!(
                    host.validate_call(&id, &old, capability),
                    Err(HostError::StaleTicket)
                );
                assert_eq!(
                    host.finish_call(&id, old, capability),
                    Err(HostError::StaleTicket)
                );
                assert_eq!(
                    host.validate_call(&other_id, &changed_direction, capability),
                    Err(HostError::StaleTicket)
                );
                assert_eq!(
                    host.validate_call(&id, &changed_direction, Capability::Status),
                    Err(HostError::CapabilityChanged)
                );
                assert_eq!(
                    host.finish_call(&id, changed_direction, Capability::Status),
                    Err(HostError::CapabilityChanged)
                );
                assert!(matches!(
                    host.begin_call("dev.ekdys.missing", capability),
                    Err(HostError::Missing)
                ));
                assert!(matches!(
                    host.begin_call(&inactive_id, capability),
                    Err(HostError::Disabled)
                ));
                assert!(matches!(
                    host.begin_call(&id, Capability::Status),
                    Err(HostError::Undeclared)
                ));
                assert_eq!(
                    host.check_call("dev.ekdys.missing", capability),
                    Err(HostError::Missing)
                );
                assert_eq!(
                    host.check_call(&inactive_id, capability),
                    Err(HostError::Disabled)
                );
                assert_eq!(
                    host.check_call(&id, Capability::Status),
                    Err(HostError::Undeclared)
                );

                // No policy retry can recover the same Host or wrap its
                // generation. Read-only management and removal still work.
                assert_eq!(
                    host.decide(&id, capability, Consent::Allow, MAX_GRANT),
                    Err(HostError::Exhausted)
                );
                assert_eq!(host.enable(&id), Err(HostError::Exhausted));
                assert_eq!(host.disable(&id), Err(HostError::Exhausted));
                assert_eq!(host.check_call(&id, capability), Err(HostError::Exhausted));
                assert_eq!(host.status(&id).unwrap().generation, generation);
                assert_eq!(host.plugin_count(), 3);
                host.uninstall(&id).unwrap();
                assert_eq!(
                    host.validate_call(&id, &removed, capability),
                    Err(HostError::StaleTicket)
                );
                host.uninstall(&other_id).unwrap();
                host.uninstall(&inactive_id).unwrap();
                assert_eq!(host.plugin_count(), 0);
                assert_eq!(host.install(manifest.clone()), Err(HostError::Exhausted));
                assert_eq!(host.plugin_count(), 0);
                assert_eq!(host.next_generation, None);

                let mut recovered = Host::new().unwrap();
                recovered.install(manifest).unwrap();
                assert_eq!(
                    recovered.check_call(&id, capability),
                    Err(HostError::Disabled)
                );
                assert!(matches!(
                    recovered.begin_call(&id, capability),
                    Err(HostError::Disabled)
                ));
                authorize(&mut recovered, &id, capability);
                assert_eq!(recovered.check_call(&id, capability), Ok(()));
                assert_eq!(
                    recovered.validate_call(&id, &removed, capability),
                    Err(HostError::StaleTicket)
                );
                let fresh = recovered.begin_call(&id, capability).unwrap();
                recovered.finish_call(&id, fresh, capability).unwrap();
            }
        }
    }
}
