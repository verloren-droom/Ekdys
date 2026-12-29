use super::*;

fn policy_manifest(id: &str) -> Manifest {
    let mut manifest = access_manifest(Capability::Echo, true);
    manifest.name = id.into();
    let mut optional = manifest.permissions[0].clone();
    optional.capability = Capability::Status;
    optional.required = false;
    manifest.permissions.push(optional);
    manifest
}

fn installed_pair() -> Host {
    let mut host = Host::new().unwrap();
    for id in ["dev.test.first", "dev.test.second"] {
        host.install(policy_manifest(id)).unwrap();
        for capability in [Capability::Echo, Capability::Status] {
            host.decide(id, capability, Consent::Allow, MAX_GRANT)
                .unwrap();
        }
        host.enable(id).unwrap();
    }
    host
}

#[test]
fn large_policy_batches_follow_installed_targets_and_commit_only_after_validation() {
    let mut host = Host::new().unwrap();
    let ids = (0..256)
        .map(|index| format!("dev.test.p{index}"))
        .collect::<Vec<_>>();
    for id in &ids {
        host.install(policy_manifest(id)).unwrap();
    }
    let mut limits = ids
        .iter()
        .map(|id| (id.as_str(), &[Capability::Echo][..]))
        .collect::<Vec<_>>();
    let next = host.next_generation;
    limits.push(("dev.test.extra", &[]));
    assert_eq!(
        host.restrict_capabilities(&limits),
        Err(HostError::InvalidPolicy)
    );
    limits.pop();
    let last = limits.len() - 1;
    limits[last].0 = limits[0].0;
    assert_eq!(
        host.restrict_capabilities(&limits),
        Err(HostError::InvalidPolicy)
    );
    assert_eq!(host.next_generation, next);
    assert!(
        host.plugins
            .values()
            .all(|plugin| plugin.allowed_capabilities.len() == 2)
    );

    limits[last].0 = &ids[last];
    host.restrict_capabilities(&limits).unwrap();
    for id in &ids {
        assert_eq!(host.plugins[id].allowed_capabilities, [Capability::Echo]);
        assert_eq!(Some(host.plugins[id].generation), next);
    }
    host.restrict_capabilities(&limits).unwrap();
    assert_eq!(host.next_generation, next.map(|n| n + 1));
}

#[test]
fn deployment_limits_validate_whole_batch_then_revoke_old_work_without_restoring_consent() {
    let mut host = installed_pair();
    let first = "dev.test.first";
    let second = "dev.test.second";
    let first_ticket = host.begin_call(first, Capability::Echo).unwrap();
    let second_ticket = host.begin_call(second, Capability::Status).unwrap();
    let before = (
        host.status(first).unwrap().generation,
        host.status(second).unwrap().generation,
        host.next_generation,
    );
    for (limits, error) in [
        (
            vec![
                (first, vec![Capability::Echo]),
                (second, vec![Capability::AppHandle]),
            ],
            HostError::Undeclared,
        ),
        (
            vec![
                (first, vec![Capability::Echo]),
                (second, vec![Capability::Echo, Capability::Echo]),
            ],
            HostError::InvalidPolicy,
        ),
        (
            vec![(first, vec![Capability::Echo]), (first, vec![])],
            HostError::InvalidPolicy,
        ),
        (
            vec![
                (first, vec![Capability::Echo]),
                ("dev.test.missing", vec![]),
            ],
            HostError::Missing,
        ),
    ] {
        let borrowed = limits
            .iter()
            .map(|(id, allowed)| (*id, allowed.as_slice()))
            .collect::<Vec<_>>();
        assert_eq!(host.restrict_capabilities(&borrowed), Err(error));
        assert_eq!(
            (
                host.status(first).unwrap().generation,
                host.status(second).unwrap().generation,
                host.next_generation
            ),
            before
        );
        host.validate_call(first, &first_ticket, Capability::Echo)
            .unwrap();
        host.validate_call(second, &second_ticket, Capability::Status)
            .unwrap();
    }

    host.restrict_capabilities(&[(first, &[Capability::Echo]), (second, &[])])
        .unwrap();
    let committed = host.status(first).unwrap().generation;
    assert_eq!(host.status(second).unwrap().generation, committed);
    assert_eq!(host.next_generation, before.2.map(|next| next + 1));
    assert_eq!(
        host.validate_call(first, &first_ticket, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    assert_eq!(
        host.validate_call(second, &second_ticket, Capability::Status),
        Err(HostError::StaleTicket)
    );
    assert_eq!(host.status(first).unwrap().state, PluginState::Enabled);
    assert_eq!(host.check_call(first, Capability::Echo), Ok(()));
    assert_eq!(
        host.check_call(first, Capability::Status),
        Err(HostError::PolicyDenied)
    );
    assert_eq!(host.status(second).unwrap().state, PluginState::Disabled);
    assert_eq!(
        host.check_call(second, Capability::Echo),
        Err(HostError::PolicyDenied)
    );
    assert_eq!(host.enable(second), Err(HostError::PolicyDenied));
    assert_eq!(
        host.decide(first, Capability::Status, Consent::Allow, MAX_GRANT),
        Err(HostError::PolicyDenied)
    );
    assert_eq!(host.status(first).unwrap().generation, committed);

    let retained = host.begin_call(first, Capability::Echo).unwrap();
    let next = host.next_generation;
    host.restrict_capabilities(&[(second, &[]), (first, &[Capability::Echo])])
        .unwrap();
    assert_eq!(host.next_generation, next);
    host.validate_call(first, &retained, Capability::Echo)
        .unwrap();
    assert_eq!(
        host.restrict_capabilities(&[(first, &[]), (second, &[Capability::Echo])]),
        Err(HostError::PolicyNotRestrictive)
    );
    host.validate_call(first, &retained, Capability::Echo)
        .unwrap();

    // A deployment allowance does not revive a separate runtime revocation.
    host.decide(first, Capability::Echo, Consent::Deny, Duration::ZERO)
        .unwrap();
    host.restrict_capabilities(&[(first, &[Capability::Echo]), (second, &[])])
        .unwrap();
    assert_eq!(host.enable(first), Err(HostError::PermissionDenied));
    authorize(&mut host, first, Capability::Echo);
    assert_eq!(
        host.validate_call(first, &retained, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    let fresh = host.begin_call(first, Capability::Echo).unwrap();
    host.finish_call(first, fresh, Capability::Echo).unwrap();
}

#[test]
fn exhausted_limit_batch_keeps_every_plugin_unchanged_and_new_host_requires_current_limits() {
    let mut host = installed_pair();
    let ids = ["dev.test.first", "dev.test.second"];
    let before = ids.map(|id| {
        (
            host.status(id).unwrap().generation,
            host.plugins[id].allowed_capabilities.clone(),
        )
    });
    let old = host.begin_call(ids[0], Capability::Echo).unwrap();
    host.next_generation = Some(u64::MAX);
    assert_eq!(
        host.restrict_capabilities(&[(ids[0], &[]), (ids[1], &[Capability::Echo])]),
        Err(HostError::Exhausted)
    );
    for (id, (generation, allowed)) in ids.iter().zip(before) {
        assert_eq!(host.status(id).unwrap().generation, generation);
        assert_eq!(host.plugins[*id].allowed_capabilities, allowed);
        assert_eq!(host.status(id).unwrap().state, PluginState::Enabled);
        assert_eq!(host.plugins[*id].grants.len(), 2);
        assert_eq!(
            host.check_call(id, Capability::Echo),
            Err(HostError::Exhausted)
        );
    }
    host.lock_authorization();
    assert!(host.authorization_locked());
    assert_eq!(host.unlock_authorization(), Err(HostError::Exhausted));

    let mut recovered = Host::new().unwrap();
    for id in ids {
        recovered.install(policy_manifest(id)).unwrap();
    }
    recovered
        .restrict_capabilities(&[(ids[0], &[]), (ids[1], &[Capability::Echo])])
        .unwrap();
    assert_eq!(
        recovered.decide(ids[0], Capability::Echo, Consent::Allow, MAX_GRANT),
        Err(HostError::PolicyDenied)
    );
    assert_eq!(recovered.enable(ids[1]), Err(HostError::PermissionDenied));
    authorize(&mut recovered, ids[1], Capability::Echo);
    assert_eq!(
        recovered.validate_call(ids[0], &old, Capability::Echo),
        Err(HostError::StaleTicket)
    );
    let fresh = recovered.begin_call(ids[1], Capability::Echo).unwrap();
    recovered
        .finish_call(ids[1], fresh, Capability::Echo)
        .unwrap();
    assert_eq!(
        recovered.check_call(ids[1], Capability::Status),
        Err(HostError::PolicyDenied)
    );
}
