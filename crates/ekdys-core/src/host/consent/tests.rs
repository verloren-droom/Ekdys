use super::*;
use crate::Manifest;

const ID: &str = "dev.test.chat";
fn host() -> Host {
    let mut host = Host::new().unwrap();
    host.install(Manifest::parse(r#"{"formatVersion":1,"id":"dev.test.chat","version":"0.1.1","publisher":"dev.test","apiVersion":1,"target":"client","entry":"plugin.js","permissions":[{"capability":"client.clipboard.read","scope":"self","purpose":"Paste text","required":false},{"capability":"client.clipboard.write","scope":"self","purpose":"Copy text","required":false}]}"#).unwrap()).unwrap();
    host.enable(ID).unwrap();
    host
}
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

#[test]
fn single_approval_preserves_other_calls_and_dependency_bindings() {
    let mut host = host();
    let mut consumer = host.plugins[ID].manifest.clone();
    consumer.id = "dev.test.consumer".into();
    consumer.dependencies.push(crate::Dependency {
        id: ID.into(),
        version: "0.1.1".into(),
        required: true,
    });
    host.install(consumer).unwrap();
    host.enable("dev.test.consumer").unwrap();
    let dependent = host
        .request_once("dev.test.consumer", Capability::ClipboardRead, deadline())
        .unwrap();
    let read = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    let write = host
        .request_once(ID, Capability::ClipboardWrite, deadline())
        .unwrap();
    let generation = host.status(ID).unwrap().generation;
    let read = host
        .resolve_once(
            read,
            Consent::Allow,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
    assert_eq!(host.status(ID).unwrap().generation, generation);
    let write = host
        .resolve_once(
            write,
            Consent::Allow,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
    host.validate_call(ID, &read, Capability::ClipboardRead)
        .unwrap();
    host.finish_call(ID, write, Capability::ClipboardWrite)
        .unwrap();
    assert!(host.inspect_consent(&dependent).is_ok());
    assert!(host.begin_call(ID, Capability::ClipboardRead).is_err());
}

#[test]
fn approval_exhaustion_fails_closed_and_server_permissions_cannot_use_once_path() {
    let mut host = host();
    let request = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    host.next_generation = Some(u64::MAX);
    assert_eq!(host.disable(ID), Err(HostError::Exhausted));
    assert_eq!(
        host.resolve_once(
            request,
            Consent::Allow,
            Instant::now() + Duration::from_secs(1)
        )
        .err(),
        Some(HostError::Exhausted)
    );
    assert!(host.plugins[ID].grants.is_empty());
    assert_eq!(
        host.check_call(ID, Capability::ClipboardRead),
        Err(HostError::Exhausted)
    );
    host.lock_authorization();
    assert_eq!(host.unlock_authorization(), Err(HostError::Exhausted));
    let mut host = Host::new().unwrap();
    host.install(Manifest::parse(r#"{"formatVersion":1,"id":"dev.test.chat","version":"0.1.1","publisher":"dev.test","apiVersion":1,"target":"server","entry":"plugin.js","permissions":[{"capability":"host.echo","scope":"self","purpose":"Echo input","required":false}]}"#).unwrap()).unwrap();
    host.enable(ID).unwrap();
    assert!(matches!(
        host.request_once(ID, Capability::Echo, deadline()),
        Err(HostError::InvalidPolicy)
    ));
    assert_eq!(
        host.check_call(ID, Capability::Echo),
        Err(HostError::PermissionDenied)
    );
}

#[test]
fn approval_reserves_only_the_original_call_and_revocation_still_wins() {
    let mut host = host();
    let first = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    let competing = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    assert_eq!(
        host.check_call(ID, Capability::ClipboardRead),
        Err(HostError::PermissionDenied)
    );
    let ticket = host
        .resolve_once(
            first,
            Consent::Allow,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
    // A distinct operation remains pending and needs its own explicit choice.
    assert!(host.inspect_consent(&competing).is_ok());
    assert_eq!(
        host.check_call(ID, Capability::ClipboardRead),
        Err(HostError::PermissionDenied)
    );
    assert_eq!(
        host.check_call(ID, Capability::ClipboardWrite),
        Err(HostError::PermissionDenied)
    );
    assert!(host.plugins[ID].grants.is_empty());
    host.validate_call(ID, &ticket, Capability::ClipboardRead)
        .unwrap();
    assert_eq!(
        host.validate_call(ID, &ticket, Capability::ClipboardWrite),
        Err(HostError::CapabilityChanged)
    );
    host.decide(ID, Capability::ClipboardRead, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert_eq!(
        host.finish_call(ID, ticket, Capability::ClipboardRead),
        Err(HostError::StaleTicket)
    );
    assert!(matches!(
        host.request_once(ID, Capability::ClipboardRead, deadline()),
        Err(HostError::PermissionDenied)
    ));
    host.reset_consent(ID, Capability::ClipboardRead).unwrap();
    assert_eq!(
        host.check_call(ID, Capability::ClipboardRead),
        Err(HostError::PermissionDenied)
    );
    let fresh = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    let ticket = host
        .resolve_once(
            fresh,
            Consent::Allow,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
    host.finish_call(ID, ticket, Capability::ClipboardRead)
        .unwrap();
    assert!(host.plugins[ID].grants.is_empty());
}

#[test]
fn grouped_selection_commits_denials_once_and_selected_tickets_remain_valid() {
    let mut host = host();
    host.decide(
        ID,
        Capability::ClipboardWrite,
        Consent::Allow,
        Duration::from_secs(10),
    )
    .unwrap();
    let old_write = host.begin_call(ID, Capability::ClipboardWrite).unwrap();
    let read = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    let write = host
        .request_once(ID, Capability::ClipboardWrite, deadline())
        .unwrap();
    let [read, write] = host
        .resolve_consents(
            [(read, Consent::Allow), (write, Consent::Deny)],
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
    assert!(write.is_none());
    host.finish_call(ID, read.unwrap(), Capability::ClipboardRead)
        .unwrap();
    assert_eq!(
        host.finish_call(ID, old_write, Capability::ClipboardWrite),
        Err(HostError::StaleTicket)
    );
    assert!(host.plugins[ID].grants.is_empty());
    assert!(
        host.request_once(ID, Capability::ClipboardWrite, deadline())
            .is_err()
    );
    host.reset_consent(ID, Capability::ClipboardWrite).unwrap();
    let read = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    let write = host
        .request_once(ID, Capability::ClipboardWrite, deadline())
        .unwrap();
    let generation = host.status(ID).unwrap().generation;
    let [read, write] = host
        .resolve_consents(
            [(read, Consent::Allow), (write, Consent::Allow)],
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
    assert_eq!(host.status(ID).unwrap().generation, generation);
    host.finish_call(ID, read.unwrap(), Capability::ClipboardRead)
        .unwrap();
    host.finish_call(ID, write.unwrap(), Capability::ClipboardWrite)
        .unwrap();
}

#[test]
fn invalid_groups_leave_all_decisions_uncommitted_and_recovery_is_explicit() {
    let mut host = host();
    for fault in [
        "duplicate",
        "foreign",
        "plugin",
        "expired",
        "deadline",
        "exhausted",
    ] {
        let read = host
            .request_once(ID, Capability::ClipboardRead, deadline())
            .unwrap();
        let mut second = if fault == "plugin" {
            let mut other = host.plugins[ID].manifest.clone();
            other.id = "dev.test.other".into();
            host.install(other).unwrap();
            host.enable("dev.test.other").unwrap();
            host.request_once("dev.test.other", Capability::ClipboardWrite, deadline())
                .unwrap()
        } else if fault == "foreign" {
            self::host()
                .request_once(ID, Capability::ClipboardWrite, deadline())
                .unwrap()
        } else {
            host.request_once(
                ID,
                if fault == "duplicate" {
                    Capability::ClipboardRead
                } else {
                    Capability::ClipboardWrite
                },
                deadline(),
            )
            .unwrap()
        };
        if fault == "expired" {
            second.deadline = Instant::now();
        }
        let execution_deadline = if fault == "deadline" {
            second.deadline + Duration::from_secs(1)
        } else {
            Instant::now() + Duration::from_secs(1)
        };
        let generation = host.status(ID).unwrap().generation;
        if fault == "exhausted" {
            host.next_generation = Some(u64::MAX);
        }
        assert!(
            host.resolve_consents(
                [(read, Consent::Deny), (second, Consent::Allow)],
                execution_deadline
            )
            .is_err()
        );
        assert_eq!(host.status(ID).unwrap().generation, generation);
        assert!(host.plugins[ID].denied.is_empty());
        assert!(host.plugins[ID].grants.is_empty());
        if fault == "exhausted" {
            host = self::host();
        }
    }
    let generation = host.status(ID).unwrap().generation;
    assert!(host.resolve_consents([], Instant::now()).is_err());
    let oversized = std::array::from_fn::<_, 9, _>(|_| {
        (
            host.request_once(ID, Capability::ClipboardRead, deadline())
                .unwrap(),
            Consent::Allow,
        )
    });
    assert!(matches!(
        host.resolve_consents(oversized, Instant::now() + Duration::from_secs(1)),
        Err(HostError::InvalidPolicy)
    ));
    assert_eq!(host.status(ID).unwrap().generation, generation);
    let read = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    host.resolve_once(
        read,
        Consent::Allow,
        Instant::now() + Duration::from_secs(1),
    )
    .unwrap();
}

#[test]
fn expired_foreign_locked_and_replaced_requests_cannot_create_permission() {
    let mut host = host();
    let mut expired = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    expired.deadline = Instant::now();
    assert_eq!(
        host.resolve_once(expired, Consent::Allow, deadline()).err(),
        Some(HostError::PermissionDenied)
    );
    let request = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    assert_eq!(
        self::host()
            .resolve_once(request, Consent::Allow, deadline())
            .err(),
        Some(HostError::StaleTicket)
    );
    let request = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    let too_late = request.deadline + Duration::from_secs(1);
    assert_eq!(
        host.resolve_once(request, Consent::Allow, too_late).err(),
        Some(HostError::InvalidLifetime)
    );
    let request = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    host.lock_authorization();
    assert_eq!(
        host.resolve_once(request, Consent::Allow, deadline()).err(),
        Some(HostError::AuthorizationLocked)
    );
    host.unlock_authorization().unwrap();
    host.enable(ID).unwrap();
    let mut ticket = host
        .resolve_once(
            host.request_once(ID, Capability::ClipboardRead, deadline())
                .unwrap(),
            Consent::Allow,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
    ticket.once_expires = Some(Instant::now());
    assert_eq!(
        host.finish_call(ID, ticket, Capability::ClipboardRead),
        Err(HostError::PermissionDenied)
    );
    let request = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    let manifest = host.plugins[ID].manifest.clone();
    host.uninstall(ID).unwrap();
    host.install(manifest).unwrap();
    host.enable(ID).unwrap();
    assert_eq!(
        host.resolve_once(request, Consent::Allow, deadline()).err(),
        Some(HostError::StaleTicket)
    );
}

#[test]
fn required_permissions_and_dependency_failures_are_never_bypassed() {
    let mut host = host();
    host.plugins.get_mut(ID).unwrap().manifest.permissions[0].required = true;
    assert!(
        host.request_once(ID, Capability::ClipboardWrite, deadline())
            .is_err()
    );
    host.decide(
        ID,
        Capability::ClipboardRead,
        Consent::Allow,
        Duration::from_secs(10),
    )
    .unwrap();
    assert!(matches!(
        host.request_once(ID, Capability::ClipboardRead, deadline()),
        Err(HostError::InvalidPolicy)
    ));
    let request = host
        .request_once(ID, Capability::ClipboardWrite, deadline())
        .unwrap();
    host.decide(ID, Capability::ClipboardRead, Consent::Deny, Duration::ZERO)
        .unwrap();
    assert!(
        host.resolve_once(request, Consent::Allow, deadline())
            .is_err()
    );
    // Changing a required provider invalidates both pending approvals and calls.
    let mut host = self::host();
    let mut provider = host.plugins[ID].manifest.clone();
    provider.id = "dev.test.provider".into();
    host.install(provider).unwrap();
    host.enable("dev.test.provider").unwrap();
    host.plugins
        .get_mut(ID)
        .unwrap()
        .manifest
        .dependencies
        .push(crate::Dependency {
            id: "dev.test.provider".into(),
            version: "0.1.1".into(),
            required: true,
        });
    host.enable(ID).unwrap();
    let request = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    host.disable("dev.test.provider").unwrap();
    assert_eq!(
        host.resolve_once(request, Consent::Allow, deadline()).err(),
        Some(HostError::DependencyUnavailable)
    );
    host.enable("dev.test.provider").unwrap();
    host.enable(ID).unwrap();
    let request = host
        .request_once(ID, Capability::ClipboardRead, deadline())
        .unwrap();
    let ticket = host
        .resolve_once(
            request,
            Consent::Allow,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
    host.disable("dev.test.provider").unwrap();
    assert_eq!(
        host.finish_call(ID, ticket, Capability::ClipboardRead),
        Err(HostError::DependencyUnavailable)
    );
}
