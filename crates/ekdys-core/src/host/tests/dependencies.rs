use super::*;
use crate::Dependency;

const PROVIDER: &str = "dev.test.provider";
const CONSUMER: &str = "dev.test.consumer";
const DOWNSTREAM: &str = "dev.test.downstream";

fn manifest(id: &str, dependencies: &[(&str, bool)]) -> Manifest {
    let mut manifest = access_manifest(Capability::Echo, true);
    manifest.name = id.into();
    manifest.dependencies = dependencies
        .iter()
        .map(|(id, required)| Dependency {
            name: (*id).into(),
            version: "0.1.1".into(),
            required: *required,
        })
        .collect();
    manifest
}

fn installed_chain() -> Host {
    let mut host = Host::new().unwrap();
    let mut provider = manifest(PROVIDER, &[]);
    let mut optional = provider.permissions[0].clone();
    optional.capability = Capability::Status;
    optional.required = false;
    provider.permissions.push(optional);
    for manifest in [
        provider,
        manifest(CONSUMER, &[(PROVIDER, true)]),
        manifest(DOWNSTREAM, &[(CONSUMER, true)]),
    ] {
        let id = manifest.name.clone();
        host.install(manifest).unwrap();
        authorize(&mut host, &id, Capability::Echo);
    }
    host
}

#[test]
fn dependency_instance_changes_reject_old_work_and_require_explicit_ordered_rebinding() {
    for change in [
        "restart",
        "required_revoke",
        "optional_grant",
        "policy",
        "reinstall",
    ] {
        let mut host = installed_chain();
        let consumer_ticket = host.begin_call(CONSUMER, Capability::Echo).unwrap();
        let downstream_ticket = host.begin_call(DOWNSTREAM, Capability::Echo).unwrap();
        match change {
            "restart" => {
                host.disable(PROVIDER).unwrap();
                assert_eq!(
                    host.check_call(CONSUMER, Capability::Echo),
                    Err(HostError::DependencyUnavailable)
                );
                host.enable(PROVIDER).unwrap();
            }
            "required_revoke" => {
                host.decide(PROVIDER, Capability::Echo, Consent::Deny, Duration::ZERO)
                    .unwrap();
                host.decide(PROVIDER, Capability::Echo, Consent::Allow, MAX_GRANT)
                    .unwrap();
                host.enable(PROVIDER).unwrap();
            }
            "optional_grant" => {
                host.decide(PROVIDER, Capability::Status, Consent::Allow, MAX_GRANT)
                    .unwrap();
            }
            "policy" => {
                host.restrict_capabilities(&[(PROVIDER, &[Capability::Echo])])
                    .unwrap();
            }
            "reinstall" => {
                host.uninstall(PROVIDER).unwrap();
                assert_eq!(
                    host.check_call(CONSUMER, Capability::Echo),
                    Err(HostError::DependencyUnavailable)
                );
                host.install(manifest(PROVIDER, &[])).unwrap();
                authorize(&mut host, PROVIDER, Capability::Echo);
            }
            _ => unreachable!(),
        }
        assert_eq!(
            host.check_call(PROVIDER, Capability::Echo),
            Ok(()),
            "{change}"
        );
        for (id, ticket) in [
            (CONSUMER, &consumer_ticket),
            (DOWNSTREAM, &downstream_ticket),
        ] {
            assert_eq!(host.status(id).unwrap().state, PluginState::Enabled);
            assert_eq!(
                host.check_call(id, Capability::Echo),
                Err(HostError::DependencyUnavailable),
                "{change}"
            );
            assert_eq!(
                host.validate_call(id, ticket, Capability::Echo),
                Err(HostError::DependencyUnavailable),
                "{change}"
            );
        }
        let unchanged = host.status(DOWNSTREAM).unwrap().generation;
        assert_eq!(
            host.enable(DOWNSTREAM),
            Err(HostError::DependencyUnavailable)
        );
        assert_eq!(host.status(DOWNSTREAM).unwrap().generation, unchanged);
        host.enable(CONSUMER).unwrap();
        assert_eq!(host.check_call(CONSUMER, Capability::Echo), Ok(()));
        assert_eq!(
            host.check_call(DOWNSTREAM, Capability::Echo),
            Err(HostError::DependencyUnavailable)
        );
        host.enable(DOWNSTREAM).unwrap();
        for (id, ticket) in [(CONSUMER, consumer_ticket), (DOWNSTREAM, downstream_ticket)] {
            assert_eq!(
                host.finish_call(id, ticket, Capability::Echo),
                Err(HostError::StaleTicket)
            );
            let fresh = host.begin_call(id, Capability::Echo).unwrap();
            assert_eq!(host.finish_call(id, fresh, Capability::Echo), Ok(()));
        }
    }
}

#[test]
fn required_dependency_checks_current_grants_and_missing_or_disabled_providers_without_mutation() {
    let mut host = Host::new().unwrap();
    host.install(manifest(CONSUMER, &[(PROVIDER, true)]))
        .unwrap();
    host.decide(CONSUMER, Capability::Echo, Consent::Allow, MAX_GRANT)
        .unwrap();
    let generation = host.status(CONSUMER).unwrap().generation;
    let next = host.next_generation;
    assert_eq!(host.enable(CONSUMER), Err(HostError::DependencyMissing));
    assert_eq!(host.status(CONSUMER).unwrap().generation, generation);
    assert_eq!(host.next_generation, next);
    host.install(manifest(PROVIDER, &[])).unwrap();
    assert_eq!(host.enable(CONSUMER), Err(HostError::DependencyUnavailable));
    authorize(&mut host, PROVIDER, Capability::Echo);
    host.enable(CONSUMER).unwrap();
    let ticket = host.begin_call(CONSUMER, Capability::Echo).unwrap();
    let provider_generation = host.status(PROVIDER).unwrap().generation;
    host.plugins
        .get_mut(PROVIDER)
        .unwrap()
        .grants
        .get_mut(&Capability::Echo)
        .unwrap()
        .expires = Instant::now();
    assert_eq!(host.status(PROVIDER).unwrap().state, PluginState::Enabled);
    assert_eq!(
        host.status(PROVIDER).unwrap().generation,
        provider_generation
    );
    assert_eq!(
        host.check_call(CONSUMER, Capability::Echo),
        Err(HostError::DependencyUnavailable)
    );
    assert_eq!(
        host.finish_call(CONSUMER, ticket, Capability::Echo),
        Err(HostError::DependencyUnavailable)
    );
    assert_eq!(host.enable(CONSUMER), Err(HostError::DependencyUnavailable));
    host.decide(PROVIDER, Capability::Echo, Consent::Allow, MAX_GRANT)
        .unwrap();
    assert_eq!(
        host.check_call(CONSUMER, Capability::Echo),
        Err(HostError::DependencyUnavailable)
    );
    host.enable(CONSUMER).unwrap();
    assert_eq!(host.check_call(CONSUMER, Capability::Echo), Ok(()));
}

#[test]
fn optional_dependencies_do_not_grant_or_enable_providers_and_present_cycles_are_atomic() {
    let mut host = Host::new().unwrap();
    host.install(manifest(CONSUMER, &[(PROVIDER, false)]))
        .unwrap();
    authorize(&mut host, CONSUMER, Capability::Echo);
    let ticket = host.begin_call(CONSUMER, Capability::Echo).unwrap();
    let generation = host.status(CONSUMER).unwrap().generation;
    let next = host.next_generation;
    // Optional installed edges participate in cycle detection, independent of
    // installation order, current grants and whether either endpoint is ready.
    assert_eq!(
        host.install(manifest(PROVIDER, &[(CONSUMER, false)])),
        Err(HostError::DependencyCycle)
    );
    assert_eq!(host.plugin_count(), 1);
    assert_eq!(host.next_generation, next);
    assert_eq!(host.status(CONSUMER).unwrap().generation, generation);
    assert_eq!(
        host.validate_call(CONSUMER, &ticket, Capability::Echo),
        Ok(())
    );
    host.install(manifest(PROVIDER, &[])).unwrap();
    assert_eq!(host.status(PROVIDER).unwrap().state, PluginState::Installed);
    assert_eq!(host.check_call(CONSUMER, Capability::Echo), Ok(()));
    assert_eq!(
        host.begin_call(PROVIDER, Capability::Echo).unwrap_err(),
        HostError::Disabled
    );
    authorize(&mut host, PROVIDER, Capability::Echo);
    host.disable(PROVIDER).unwrap();
    assert_eq!(host.finish_call(CONSUMER, ticket, Capability::Echo), Ok(()));
    assert_eq!(host.status(PROVIDER).unwrap().state, PluginState::Disabled);

    let mut cycle = Host::new().unwrap();
    cycle
        .install(manifest(PROVIDER, &[(CONSUMER, true)]))
        .unwrap();
    cycle
        .install(manifest(CONSUMER, &[(DOWNSTREAM, false)]))
        .unwrap();
    let next = cycle.next_generation;
    assert_eq!(
        cycle.install(manifest(DOWNSTREAM, &[(PROVIDER, true)])),
        Err(HostError::DependencyCycle)
    );
    assert_eq!(cycle.plugin_count(), 2);
    assert_eq!(cycle.next_generation, next);
}

#[test]
fn maximum_plugin_graph_with_shared_dependencies_remains_valid_and_recovers_in_order() {
    let mut host = Host::new().unwrap();
    let ids: Vec<_> = (0..MAX_PLUGINS)
        .map(|index| format!("dev.test.p{index}"))
        .collect();
    for (index, id) in ids.iter().enumerate() {
        let dependencies: Vec<_> = ids[index.saturating_sub(crate::MAX_DEPENDENCIES)..index]
            .iter()
            .map(|id| (id.as_str(), true))
            .collect();
        host.install(manifest(id, &dependencies)).unwrap();
        authorize(&mut host, id, Capability::Echo);
    }
    let last = ids.last().unwrap();
    let ticket = host.begin_call(last, Capability::Echo).unwrap();
    assert_eq!(host.check_call(last, Capability::Echo), Ok(()));
    host.disable(&ids[0]).unwrap();
    host.enable(&ids[0]).unwrap();
    assert_eq!(
        host.validate_call(last, &ticket, Capability::Echo),
        Err(HostError::DependencyUnavailable)
    );
    for id in &ids[1..] {
        host.enable(id).unwrap();
    }
    assert_eq!(host.plugin_count(), MAX_PLUGINS);
    assert_eq!(
        host.finish_call(last, ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    let fresh = host.begin_call(last, Capability::Echo).unwrap();
    host.finish_call(last, fresh, Capability::Echo).unwrap();
}
