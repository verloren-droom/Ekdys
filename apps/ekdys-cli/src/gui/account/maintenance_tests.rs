use super::super::{Connection, Operation};
use super::device_tests::NoNetwork;
use super::*;
use std::cell::{Cell, RefCell};

mod media;

#[derive(Default)]
struct DecisionsProbe {
    reads: Cell<usize>,
    sweeps: Cell<usize>,
    current: RefCell<Selections>,
    revoke_after_read: Cell<Option<[u8; 32]>>,
}

impl Decisions for DecisionsProbe {
    fn for_account(&self, _: &str) -> Result<Selections, &'static str> {
        self.sweeps.set(self.sweeps.get() + 1);
        Ok(self.current.borrow().clone())
    }

    fn get(&self, package: &[u8; 32], _: &str) -> Result<Option<Vec<Capability>>, &'static str> {
        self.reads.set(self.reads.get() + 1);
        let selected = self.current.borrow().get(package).cloned();
        if self.revoke_after_read.get() == Some(*package) {
            self.current.borrow_mut().remove(package);
        }
        Ok(selected)
    }
    fn update(&self, _: &[u8; 32], _: &str, _: &[Capability]) -> Result<(), &'static str> {
        panic!("maintenance must not rewrite decisions")
    }
}

impl super::super::ApprovalStore for &DecisionsProbe {
    fn get(&self, package: &[u8; 32]) -> Result<Option<Vec<Capability>>, &'static str> {
        Decisions::get(*self, package, "local")
    }

    fn update(&self, _: &[u8; 32], _: &[Capability]) -> Result<(), &'static str> {
        panic!("renewal must not change the stored approval")
    }

    fn revoke_packages(&self, _: &[[u8; 32]]) -> Result<(), &'static str> {
        panic!("renewal must not revoke the stored approval")
    }
}

fn workspaces(store: &DecisionsProbe, count: u64) -> Workspace<'_> {
    let mut windows = std::collections::HashMap::new();
    for id in 1..=count {
        let manifest = json!({"formatVersion":1,"apiVersion":1,"name":format!("dev.example.widget{id}"),
            "version":"0.1.1","target":"client","main":"plugin.js",
            "contributions":[{"type":"ui.navigation","label":"Test"}],
            "permissions":[
                {"capability":"client.notification.show","required":false,"scope":"self","purpose":"Test"}]});
        let package = Package::from_parts(&manifest.to_string(), "null".into()).unwrap();
        let digest = *package.sha256();
        let mut runtime = Runtime::new(package, Path::new("unused"), id, true).unwrap();
        runtime
            .grant(
                &[Capability::NotificationShow],
                Instant::now() + WIDGET_LIFETIME,
            )
            .unwrap();
        runtime.remembered = true;
        runtime
            .mount_with(|_, _| {
                Ok(
                    json!({"widgetVersion":1,"state":null,"view":{"text":"","layout":"conversation","syncAction":"sync","notificationAction":"alert",
                        "actions":[{"id":"alert","label":"Notify","device":"client.notification.show"}],
                        "input":{"id":"send","label":"Message","maxBytes":384},
                        "attachments":{"send":"send-file","read":"read-file","label":"File","maxBytes":4608,"maxCount":1,"formats":["txt"]},
                        "navigation":{"id":"choose","label":"Pages","emptyText":"Empty",
                            "selected":"room","items":[{"id":"room","label":"Room"}]}
                    }})
                        .to_string(),
                )
            })
            .unwrap();
        store
            .current
            .borrow_mut()
            .insert(digest, runtime.selected.clone());
        windows.insert(
            id,
            Active {
                runtime,
                lease: None,
                _installation: None,
            },
        );
    }
    let mut workspace = Workspace::with_decisions(store, "deployment", "user");
    workspace.active = windows.remove(&1);
    workspace.windows = windows;
    workspace
}

fn local(store: &DecisionsProbe, count: u64) -> Connection<'_, &DecisionsProbe> {
    let workspace = workspaces(store, count);
    Connection {
        windows: workspace
            .windows
            .into_iter()
            .map(|(id, active)| (id, active.runtime))
            .collect(),
        active: workspace.active.map(|active| active.runtime),
        worker: Path::new("unused"),
        library: None,
        approvals: HashMap::new(),
        remembered: Some(store),
        update: None,
    }
}

#[test]
fn maintenance_reads_one_current_decision_record_for_all_workspaces() {
    let store = DecisionsProbe::default();
    let mut workspace = workspaces(&store, 64);
    let mut session = NoNetwork::default();
    store
        .current
        .borrow_mut()
        .remove(workspace.windows[&2].runtime.package.sha256());
    store.current.borrow_mut().insert(
        *workspace.windows[&3].runtime.package.sha256(),
        vec![Capability::BackgroundRun],
    );
    workspace.expire(&mut session).unwrap();
    assert!(workspace.active.is_some());
    assert_eq!(workspace.windows.len(), 61);
    assert!(!workspace.windows.contains_key(&2) && !workspace.windows.contains_key(&3));
    assert_eq!(store.sweeps.get(), 1);
    workspace.close(&mut session).unwrap();
    workspace.expire(&mut session).unwrap();
    assert_eq!(store.sweeps.get(), 1);
}

fn notify(workspace: &mut Workspace<'_>, session: &mut NoNetwork, id: u64) -> Outcome {
    workspace.expire(session).unwrap();
    let request = serde_json::from_value(json!({
        "operation":"action","widgetId":id,"revision":1,"action":"alert"
    }))
    .unwrap();
    assert!(!workspace.is_attachment(&request));
    let mut account = Account::new(session, "synthetic", &|| Ok(()), None, false);
    workspace.handle(request, id, &mut account, None).unwrap()
}

#[test]
fn one_round_checks_every_target_before_action_and_delivery_without_repeated_sweeps() {
    let store = DecisionsProbe::default();
    let mut workspace = workspaces(&store, 64);
    let mut session = NoNetwork::default();
    for id in 1..=64 {
        assert!(matches!(
            notify(&mut workspace, &mut session, id),
            Outcome::View(reply) if reply["status"] == "device_request"
        ));
    }
    assert_eq!((store.sweeps.get(), store.reads.get()), (1, 128));
    let next = workspace.next_maintenance;
    for id in (1..=64).rev() {
        assert!(matches!(
            notify(&mut workspace, &mut session, id),
            Outcome::View(reply) if reply["status"] == "device_request"
        ));
    }
    assert_eq!(workspace.next_maintenance, next);
    assert_eq!((store.sweeps.get(), store.reads.get()), (1, 256));
}

fn expect_release(active: &mut Active<'_>, session: &mut NoNetwork) {
    let id = [7; 32];
    active.lease = Some(PluginLease {
        id: Zeroizing::new(id),
        background: false,
    });
    session.expected_close = Some((*active.runtime.package.sha256(), id));
}

#[test]
fn hiding_releases_only_foreground_leases_and_keeps_widgets_mounted() {
    let store = DecisionsProbe::default();
    for foreground in [1, 2] {
        let mut workspace = workspaces(&store, 3);
        let mut session = NoNetwork::default();
        let main = workspace.active.as_mut().unwrap();
        let detached = workspace.windows.get_mut(&2).unwrap();
        let (release, keep) = if foreground == 1 {
            (main, detached)
        } else {
            (detached, main)
        };
        expect_release(release, &mut session);
        keep.lease = Some(PluginLease {
            id: Zeroizing::new([5; 32]),
            background: true,
        });
        for sequence in [4, 5] {
            let mut account = Account::new(&mut session, "synthetic", &|| Ok(()), None, false);
            let request =
                serde_json::from_value(json!({"operation":"release_foreground"})).unwrap();
            let outcome = workspace
                .handle(request, sequence, &mut account, None)
                .unwrap();
            assert_eq!(
                outcome.receipt(sequence, &workspace, &account),
                json!({"sequence":sequence,"status":"foreground_released"})
            );
            assert!(session.expected_close.is_none());
            assert!(workspace.lease(foreground).is_none());
            assert_eq!(*workspace.lease(3 - foreground).unwrap().id, [5; 32]);
            assert!(workspace.lease(3).is_none());
            assert!(workspace.active.as_ref().unwrap().runtime.widget.is_some());
            assert_eq!(workspace.windows.len(), 2);
            assert!(
                workspace
                    .windows
                    .values()
                    .all(|w| w.runtime.widget.is_some())
            );
        }
    }
    assert!(
        serde_json::from_value::<Request>(json!({"operation":"release_foreground","widgetId":1}))
            .is_err()
    );
}

#[test]
fn an_unconfirmed_foreground_release_ends_the_account_channel() {
    let store = DecisionsProbe::default();
    let mut workspace = workspaces(&store, 2);
    let mut session = NoNetwork {
        fail_close: true,
        ..Default::default()
    };
    expect_release(workspace.windows.get_mut(&2).unwrap(), &mut session);
    let mut account = Account::new(&mut session, "synthetic", &|| Ok(()), None, false);
    assert!(matches!(
        workspace.handle(Request::ReleaseForeground {}, 3, &mut account, None),
        Err("account_workspace_transport")
    ));
    assert!(workspace.lease(2).is_none());
}

#[test]
fn continuous_commands_do_not_defer_a_different_windows_deadline_or_revocation() {
    let store = DecisionsProbe::default();
    let mut workspace = workspaces(&store, 3);
    let mut session = NoNetwork::default();
    let now = Instant::now();
    let earliest = now + std::time::Duration::from_secs(3);
    let other = workspace.windows.get_mut(&2).unwrap();
    other.runtime.remembered = false;
    other.runtime.deadline = earliest;
    expect_release(other, &mut session);
    workspace.sweep(&mut session, now).unwrap();
    assert_eq!(workspace.wake_at(now + live::HEARTBEAT), earliest);
    for _ in 0..8 {
        assert!(matches!(
            notify(&mut workspace, &mut session, 1),
            Outcome::View(_)
        ));
        assert_eq!(workspace.next_maintenance, Some(earliest));
        assert_eq!(workspace.windows[&2].runtime.deadline, earliest);
    }
    workspace.sweep(&mut session, earliest).unwrap();
    assert!(!workspace.windows.contains_key(&2));
    assert!(session.expected_close.is_none());
    let other = workspace.windows.get_mut(&3).unwrap();
    expect_release(other, &mut session);
    store
        .current
        .borrow_mut()
        .remove(other.runtime.package.sha256());
    assert!(matches!(
        notify(&mut workspace, &mut session, 1),
        Outcome::View(_)
    ));
    assert_eq!(workspace.next_maintenance, Some(earliest + live::HEARTBEAT));
    // A command received at the review boundary must do the same work as an idle wake.
    workspace.next_maintenance = Some(Instant::now());
    assert!(matches!(
        notify(&mut workspace, &mut session, 1),
        Outcome::View(_)
    ));
    assert!(workspace.windows.is_empty() && session.expected_close.is_none());
    assert_eq!(store.sweeps.get(), 3);
}

#[test]
fn account_maintenance_preserves_the_grant_through_the_last_heartbeat() {
    let store = DecisionsProbe::default();
    let mut workspace = workspaces(&store, 1);
    let mut session = NoNetwork::default();
    let now = Instant::now();
    let end = live::Lifetime::new(now).end();
    let runtime = &workspace.active.as_ref().unwrap().runtime;
    assert!(end < runtime.maintenance_at());
    let deadline = runtime.deadline;
    let permit = runtime
        .host
        .begin_call(
            &runtime.package.manifest().name,
            Capability::NotificationShow,
        )
        .unwrap();
    workspace
        .sweep(&mut session, end - live::HEARTBEAT)
        .unwrap();
    assert_eq!(workspace.wake_at(end), end);
    let runtime = &workspace.active.as_ref().unwrap().runtime;
    assert_eq!(runtime.deadline, deadline);
    runtime
        .host
        .finish_call(
            &runtime.package.manifest().name,
            permit,
            Capability::NotificationShow,
        )
        .unwrap();
}

#[test]
fn only_a_matching_live_local_grant_can_renew() {
    let store = DecisionsProbe::default();
    let mut connection = local(&store, 4);
    let now = Instant::now();
    let deadline = now + std::time::Duration::from_secs(10);
    connection.active.as_mut().unwrap().deadline = deadline;
    for runtime in connection.windows.values_mut() {
        runtime.deadline = deadline;
    }
    connection.windows.get_mut(&2).unwrap().remembered = false;
    let renewal = connection.release_expired(now).unwrap();
    assert!(now < renewal && renewal < deadline);
    assert_eq!(connection.active.as_ref().unwrap().deadline, deadline);
    store
        .current
        .borrow_mut()
        .remove(connection.windows[&3].package.sha256());
    let denied = connection.windows.get_mut(&4).unwrap();
    denied
        .host
        .decide(
            &denied.package.manifest().name,
            Capability::NotificationShow,
            super::super::Consent::Deny,
            std::time::Duration::ZERO,
        )
        .unwrap();
    assert_eq!(connection.release_expired(renewal), Some(deadline));
    assert_eq!(connection.windows.len(), 1);
    assert_eq!(connection.windows[&2].deadline, deadline);
    let active = connection.active.as_ref().unwrap();
    assert!(active.deadline > deadline);
    assert!(
        active
            .widget
            .as_ref()
            .unwrap()
            .snapshot(&active.host)
            .is_ok()
    );
    assert!(
        connection
            .release_expired(deadline)
            .is_some_and(|at| at > deadline)
    );
    assert!(connection.windows.is_empty());
}

#[test]
fn a_late_wake_does_not_revive_expired_grants_or_drop_other_windows() {
    let store = DecisionsProbe::default();
    let mut workspace = workspaces(&store, 2);
    let mut session = NoNetwork::default();
    let main = workspace.active.as_mut().unwrap();
    expect_release(main, &mut session);
    main.runtime.deadline = Instant::now();
    workspace.expire(&mut session).unwrap();
    assert!(workspace.active.is_none() && session.expected_close.is_none());
    assert!(matches!(
        notify(&mut workspace, &mut session, 1),
        Outcome::Rejected("gui_widget_stale")
    ));
    assert!(matches!(
        notify(&mut workspace, &mut session, 2),
        Outcome::View(_)
    ));
    let last = workspace.windows.get_mut(&2).unwrap();
    expect_release(last, &mut session);
    last.runtime.deadline = Instant::now();
    assert!(matches!(
        notify(&mut workspace, &mut session, 2),
        Outcome::Rejected("gui_permission_expired")
    ));
    assert!(session.expected_close.is_none() && workspace.windows.is_empty());
    let heartbeat = Instant::now() + live::HEARTBEAT;
    assert_eq!(workspace.wake_at(heartbeat), heartbeat);
}

#[test]
fn local_idle_renewal_rechecks_only_due_grants_and_expires_a_late_action() {
    let store = DecisionsProbe::default();
    let mut connection = local(&store, 3);
    let now = Instant::now();
    let main = connection.active.as_mut().unwrap();
    let deadline = now + std::time::Duration::from_secs(10);
    main.deadline = deadline;
    let due = main.maintenance_at();
    assert_eq!(connection.release_expired(now), Some(due));
    assert_eq!(store.reads.get(), 0);
    assert!(
        connection
            .release_expired(due)
            .is_some_and(|at| at > deadline)
    );
    assert_eq!(store.reads.get(), 1);
    let main = connection.active.as_mut().unwrap();
    assert!(main.deadline > deadline);
    main.deadline = Instant::now();
    let request = serde_json::from_value(json!({
        "operation":"action","widgetId":1,"revision":1,"action":"alert"
    }))
    .unwrap();
    assert_eq!(
        connection.perform(request, 3).unwrap_err().code(),
        "gui_permission_expired"
    );
    assert!(connection.active.is_none());
    store
        .revoke_after_read
        .set(Some(*connection.windows[&3].package.sha256()));
    let request = serde_json::from_value(json!({
        "operation":"action","widgetId":3,"revision":1,"action":"alert"
    }))
    .unwrap();
    assert_eq!(
        connection.perform(request, 4).unwrap_err().code(),
        "gui_permission_state_changed"
    );
    assert!(!connection.windows.contains_key(&3));
    let other = connection.windows.get_mut(&2).unwrap();
    other.deadline = deadline;
    store.current.borrow_mut().remove(other.package.sha256());
    assert_eq!(connection.release_expired(due), None);
    assert!(connection.windows.is_empty());
}

#[test]
fn local_device_keeps_both_tickets_until_the_original_reply_then_renews() {
    let store = DecisionsProbe::default();
    let mut connection = local(&store, 1);
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    let main = connection.active.as_mut().unwrap();
    main.deadline = deadline;
    let due = main.maintenance_at();
    let mut action = json!({"operation":"action","widgetId":1,"revision":1,"action":"alert"});
    let start = connection
        .perform(serde_json::from_value(action.clone()).unwrap(), 2)
        .unwrap();
    assert_eq!(start["status"], "device_request");
    assert_eq!(connection.release_expired(due), Some(deadline));
    action["device"] = json!({"request":start["request"], "result":{"status":"authorized"}});
    let ready = connection
        .perform(serde_json::from_value(action.clone()).unwrap(), 3)
        .unwrap();
    assert_eq!(ready["status"], "device_ready");
    assert_eq!(connection.release_expired(due), Some(deadline));
    // Exercise the per-command check as well as the preceding idle wake.
    let main = connection.active.as_mut().unwrap();
    main.refresh_local(connection.remembered.as_ref(), due)
        .unwrap();
    action["device"]["result"]["status"] = "ok".into();
    let Operation::Action(reply) = serde_json::from_value(action).unwrap() else {
        unreachable!()
    };
    let end = main
        .action_with(reply, |_, input| {
            assert_eq!(
                ekdys_core::parse_json(input).unwrap()["event"]["deviceResult"]["status"],
                "ok"
            );
            Ok(
                json!({"widgetVersion":1,"state":null,"view":{"text":"Delivered","actions":[]}})
                    .to_string(),
            )
        })
        .unwrap();
    assert_eq!(end["revision"], 2);
    assert!(
        connection
            .release_expired(due)
            .is_some_and(|next| next > deadline)
    );
    let main = connection.active.as_ref().unwrap();
    assert_eq!(
        main.widget
            .as_ref()
            .unwrap()
            .snapshot(&main.host)
            .unwrap()
            .view()
            .text(),
        "Delivered"
    );
}

#[test]
fn waiting_for_a_device_never_extends_a_revoked_or_expired_grant() {
    let store = DecisionsProbe::default();
    for revoked in [false, true] {
        let mut connection = local(&store, 1);
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let main = connection.active.as_mut().unwrap();
        main.deadline = deadline;
        let digest = *main.package.sha256();
        let mut action = json!({"operation":"action","widgetId":1,"revision":1,"action":"alert"});
        let start = connection
            .perform(serde_json::from_value(action.clone()).unwrap(), 2)
            .unwrap();
        assert_eq!(start["status"], "device_request");
        let expected = if revoked {
            store.current.borrow_mut().remove(&digest);
            "gui_permission_state_changed"
        } else {
            assert_eq!(connection.release_expired(deadline), None);
            "gui_widget_unavailable"
        };
        action["device"] = json!({"request":start["request"], "result":{"status":"authorized"}});
        let error = connection
            .perform(serde_json::from_value(action).unwrap(), 3)
            .unwrap_err();
        assert_eq!(error.code(), expected);
        assert!(connection.active.is_none());
    }
}

#[test]
fn local_separation_rechecks_the_exact_target_even_after_detachment() {
    let store = DecisionsProbe::default();
    let mut connection = local(&store, 3);
    let separate = |widget_id| Operation::Separate { widget_id };
    assert_eq!(
        connection.manage(separate(2), 4).unwrap()["status"],
        "separated"
    );
    store
        .current
        .borrow_mut()
        .remove(connection.windows[&2].package.sha256());
    assert_eq!(
        connection.manage(separate(2), 5).unwrap_err().code(),
        "gui_permission_state_changed"
    );
    assert!(!connection.windows.contains_key(&2));
    assert_eq!(connection.active.as_ref().unwrap().id, 1);
    store
        .current
        .borrow_mut()
        .remove(connection.active.as_ref().unwrap().package.sha256());
    assert_eq!(
        connection.manage(separate(1), 6).unwrap_err().code(),
        "gui_permission_state_changed"
    );
    assert!(connection.active.is_none());
    assert!(connection.windows.contains_key(&3));
    connection.windows.get_mut(&3).unwrap().deadline = Instant::now();
    assert_eq!(
        connection.manage(separate(3), 7).unwrap_err().code(),
        "gui_permission_expired"
    );
    assert!(connection.windows.is_empty());
    assert_eq!(
        connection.manage(separate(3), 8).unwrap_err().code(),
        "gui_widget_stale"
    );
}

#[test]
fn a_grant_revoked_during_an_action_cannot_deliver_or_qualify_as_an_attachment() {
    let store = DecisionsProbe::default();
    let mut workspace = workspaces(&store, 3);
    let mut session = NoNetwork::default();
    workspace.expire(&mut session).unwrap();
    let attachment = serde_json::from_value(json!({
        "operation":"action","widgetId":2,"revision":1,"action":"send-file"
    }))
    .unwrap();
    assert!(workspace.is_attachment(&attachment));
    let second = workspace.windows.get_mut(&2).unwrap();
    expect_release(second, &mut session);
    store
        .current
        .borrow_mut()
        .remove(second.runtime.package.sha256());
    assert!(!workspace.is_attachment(&attachment));
    assert!(matches!(
        notify(&mut workspace, &mut session, 2),
        Outcome::Rejected("gui_permission_state_changed")
    ));
    assert!(session.expected_close.is_none() && !workspace.windows.contains_key(&2));
    let third = workspace.windows.get_mut(&3).unwrap();
    expect_release(third, &mut session);
    store
        .revoke_after_read
        .set(Some(*third.runtime.package.sha256()));
    assert!(matches!(
        notify(&mut workspace, &mut session, 3),
        Outcome::Rejected("gui_permission_state_changed")
    ));
    assert!(session.expected_close.is_none() && !workspace.windows.contains_key(&3));
    assert_eq!(store.sweeps.get(), 1);
    assert!(matches!(
        notify(&mut workspace, &mut session, 1),
        Outcome::View(_)
    ));
}

#[test]
fn a_detached_target_is_checked_even_when_separation_is_repeated() {
    let store = DecisionsProbe::default();
    let mut workspace = workspaces(&store, 2);
    let mut session = NoNetwork::default();
    workspace.expire(&mut session).unwrap();
    store
        .current
        .borrow_mut()
        .remove(workspace.windows[&2].runtime.package.sha256());
    let mut account = Account::new(&mut session, "synthetic", &|| Ok(()), None, false);
    assert!(matches!(
        workspace.handle(Request::Separate { widget_id: 2 }, 3, &mut account, None),
        Ok(Outcome::Rejected("gui_permission_state_changed"))
    ));
    assert_eq!(workspace.active.unwrap().runtime.id, 1);
    assert!(workspace.windows.is_empty());
}
