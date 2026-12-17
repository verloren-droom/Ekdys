use super::*;
use crate::{Contribution, MAX_CONTRIBUTIONS};

#[test]
fn invalid_contributions_install_atomically_and_valid_declarations_do_not_grant() {
    let mut host = Host::new().unwrap();
    let retained = access_manifest(Capability::Echo, true);
    let retained_id = retained.name.clone();
    host.install(retained).unwrap();
    authorize(&mut host, &retained_id, Capability::Echo);
    let ticket = host.begin_call(&retained_id, Capability::Echo).unwrap();
    let generation = host.status(&retained_id).unwrap().generation;
    let next_generation = host.next_generation;

    let mut candidate = Manifest::parse(MANIFEST).unwrap();
    candidate.name = "dev.test.subscriber".into();
    candidate.permissions = [
        Capability::EventSubscribe,
        Capability::EventRead,
        Capability::AppInvoke,
    ]
    .into_iter()
    .map(|capability| crate::Permission {
        capability,
        scope: "app:dev.test.application/main".into(),
        purpose: "Observe selected public application events".into(),
        required: true,
    })
    .collect();
    candidate.contributions = (0..MAX_CONTRIBUTIONS)
        .map(|index| Contribution::EventSubscription {
            id: format!("on-event-{index}"),
            topic: format!("event-{index}"),
        })
        .collect();

    for invalidity in [
        "duplicate-id",
        "duplicate-topic",
        "over-limit",
        "missing-permission",
        "other-scope",
    ] {
        let mut invalid = candidate.clone();
        match invalidity {
            "duplicate-id" => {
                let Contribution::EventSubscription { id, .. } = &mut invalid.contributions[1]
                else {
                    unreachable!()
                };
                *id = "on-event-0".into();
            }
            "duplicate-topic" => {
                let Contribution::EventSubscription { topic, .. } = &mut invalid.contributions[1]
                else {
                    unreachable!()
                };
                *topic = "event-0".into();
            }
            "over-limit" => invalid.contributions.push(Contribution::EventSubscription {
                id: "on-overflow".into(),
                topic: "overflow".into(),
            }),
            "missing-permission" => {
                invalid.permissions.pop();
            }
            _ => invalid.permissions[1].scope = "app:dev.test.other/main".into(),
        }
        assert_eq!(
            host.install(invalid),
            Err(HostError::InvalidManifest),
            "{invalidity}"
        );
        assert_eq!(host.plugin_count(), 1);
        assert_eq!(host.next_generation, next_generation);
        assert_eq!(host.status(&retained_id).unwrap().generation, generation);
        assert_eq!(
            host.validate_call(&retained_id, &ticket, Capability::Echo),
            Ok(())
        );
    }

    host.install(candidate).unwrap();
    assert_eq!(host.plugin_count(), 2);
    assert_eq!(
        host.status("dev.test.subscriber").unwrap().state,
        PluginState::Installed
    );
    assert_eq!(
        host.enable("dev.test.subscriber"),
        Err(HostError::PermissionDenied)
    );
    assert!(host.plugins["dev.test.subscriber"].grants.is_empty());
    assert_eq!(
        host.finish_call(&retained_id, ticket, Capability::Echo),
        Ok(())
    );
}
