use super::*;
use crate::authorization::policy::AuthorizationPolicy;

#[test]
fn typed_user_revocation_clears_state_and_requires_fresh_consent_without_resetting_request_floors()
{
    let (mut actor, _) = availability_actor(Duration::from_secs(60));
    let (sender, sender_closed) = actor.connect(1, 1);
    let (peer, peer_closed) = actor.connect(2, 1);
    let original = receive(&sender);
    assert_eq!(receive(&peer), original);
    actor.send(input_from_snapshot(
        1,
        1,
        &original,
        "before a new decision",
    ));
    assert_eq!(receive(&sender)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 2, 1, 1, 1);
    assert_count_snapshot(&receive(&peer), 2, 1, 0, 1);
    let before = actor.metrics();

    assert_eq!(
        actor.control("revoke app"),
        "control_rejected unknown_control",
        "application decisions use the typed trusted route"
    );
    assert_eq!(
        actor.control_action(ControlAction::RevokeApplication(Capability::AppHandle)),
        "control_ok"
    );
    let unavailable = json!({"version":1,"kind":"unavailable","code":"plugin_disabled"});
    assert_eq!(receive(&sender), unavailable);
    assert_eq!(receive(&peer), unavailable);
    assert_control_status(
        &actor,
        "disabled",
        Some("plugin_disabled"),
        Some(("enabled", Some("dependency_unavailable"))),
    );
    assert_eq!(
        actor.control("start app"),
        "control_rejected permission_denied"
    );
    assert_eq!(
        actor.metrics()["application_execution"],
        before["application_execution"]
    );
    assert!(!sender_closed.load(Ordering::Acquire));
    assert!(!peer_closed.load(Ordering::Acquire));

    assert_eq!(
        actor.control_action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    assert_eq!(receive(&sender), unavailable);
    assert_eq!(receive(&peer), unavailable);
    assert_control_status(
        &actor,
        "disabled",
        Some("plugin_disabled"),
        Some(("enabled", Some("dependency_unavailable"))),
    );
    assert_eq!(
        actor.metrics()["application_execution"],
        before["application_execution"]
    );
    assert_eq!(actor.control("start app"), "control_ok");
    let restored = receive(&sender);
    assert_count_snapshot(&restored, 3, 3, 1, 0);
    assert_count_snapshot(&receive(&peer), 3, 3, 0, 0);
    actor.send(input_from_snapshot(
        1,
        2,
        &restored,
        "fresh operation after consent",
    ));
    assert_eq!(receive(&sender)["status"], "accepted");
    assert_count_snapshot(&receive(&sender), 4, 3, 2, 1);
    assert_count_snapshot(&receive(&peer), 4, 3, 0, 1);
    assert_eq!(actor.metrics()["accepted"], 2);
    actor.stop();
    assert!(sender_closed.load(Ordering::Acquire));
    assert!(peer_closed.load(Ordering::Acquire));
    assert_eq!(sender.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(peer.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(actor.actor_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.actor_metrics.snapshot().depth, 0);
    drop(sender);
    drop(peer);
    assert_eq!(actor.outbound_metrics.snapshot().active_queues, 0);
    assert_eq!(actor.outbound_metrics.snapshot().depth, 0);
}

#[test]
fn typed_deployment_revocation_notifies_both_clients_and_management_cannot_restore_it() {
    let (mut actor, _) = availability_actor(Duration::from_secs(60));
    let (sender, sender_closed) = actor.connect(1, 1);
    let (peer, peer_closed) = actor.connect(2, 1);
    let original = receive(&sender);
    assert_eq!(receive(&peer), original);
    actor.send(input_from_snapshot(
        1,
        1,
        &original,
        "before signed policy revocation",
    ));
    assert_eq!(receive(&sender)["status"], "accepted");
    let committed = receive(&sender);
    assert_eq!(receive(&peer)["revision"], committed["revision"]);
    let metrics = actor.metrics();
    let revoked = AuthorizationPolicy::from_value(json!([])).unwrap();
    assert_eq!(
        actor.control_action(ControlAction::ApplyAuthorization(revoked)),
        "control_ok"
    );
    let unavailable = json!({"version":1,"kind":"unavailable","code":"policy_denied"});
    assert_eq!(receive(&sender), unavailable);
    assert_eq!(receive(&peer), unavailable);
    assert!(!sender_closed.load(Ordering::Acquire));
    assert!(!peer_closed.load(Ordering::Acquire));
    let status = parse_json(&actor.control("status")).unwrap();
    for target in ["application", "extension"] {
        assert_eq!(status[target]["state"], "disabled");
        assert_eq!(status[target]["call_error"], "policy_denied");
    }
    assert_eq!(
        actor.control_action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_rejected policy_denied"
    );
    assert_eq!(
        actor.control_action(ControlAction::ApproveExtension(Capability::EventRead)),
        "control_rejected policy_denied"
    );
    assert_eq!(actor.control("start app"), "control_rejected policy_denied");
    assert_eq!(
        actor.control("start extension"),
        "control_rejected policy_denied"
    );
    assert_eq!(
        actor.control("apply authorization"),
        "control_rejected unknown_control"
    );
    let after = actor.metrics();
    assert_eq!(after["accepted"], metrics["accepted"]);
    assert_eq!(
        after["application_execution"],
        metrics["application_execution"]
    );
    assert!(matches!(sender.try_recv(), Err(TryRecvError::Empty)));
    assert!(matches!(peer.try_recv(), Err(TryRecvError::Empty)));
    actor.stop();
    assert!(sender_closed.load(Ordering::Acquire));
    assert!(peer_closed.load(Ordering::Acquire));
}
