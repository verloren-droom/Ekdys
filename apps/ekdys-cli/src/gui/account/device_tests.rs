use super::*;
use std::cell::Cell;

#[derive(Default)]
pub(super) struct NoNetwork {
    pub(super) expected_close: Option<([u8; 32], [u8; 32])>,
    pub(super) fail_close: bool,
}
impl PluginConnection for NoNetwork {
    fn device_presence(
        &mut self,
        _: Option<ekdys_peer::account::presence::Platform>,
    ) -> Result<ekdys_peer::account::presence::Listing, &'static str> {
        panic!("local interaction must not publish presence")
    }

    fn device_connection(
        &mut self,
        _: &presence::ConnectionRequest,
    ) -> Result<Option<presence::Connection>, &'static str> {
        panic!("local interaction must not request a device connection")
    }

    fn open_plugin(&mut self, _: &[u8; 32], _: bool) -> Result<OpenReply<Lease>, &'static str> {
        panic!("a local device request must not open a server connection")
    }
    fn close_plugin(&mut self, package: &[u8; 32], lease: &[u8; 32]) -> Result<bool, &'static str> {
        assert_eq!(self.expected_close.take(), Some((*package, *lease)));
        if self.fail_close {
            return Err("account_workspace_transport");
        }
        Ok(true)
    }
    fn call_plugin(
        &mut self,
        _: &[u8; 32],
        _: &[u8; 32],
        _: &str,
        _: bool,
    ) -> Result<CallReply, &'static str> {
        panic!("device authorization must not send data to a server")
    }
}

#[test]
fn account_must_still_be_current_when_the_system_answers() {
    let manifest = json!({"formatVersion":1,"apiVersion":1,"name":"dev.example.camera",
            "version":"0.1.1","target":"client","main":"plugin.js",
            "contributions":[{"type":"ui.navigation","label":"Test"}],
            "permissions":[
                {"capability":"client.camera.capture","required":false,"scope":"self","purpose":"Take one photo"}]});
    let worker = Path::new("unused");
    let mut runtime = Runtime::new(
        Package::from_parts(&manifest.to_string(), "null".into()).unwrap(),
        worker,
        7,
        false,
    )
    .unwrap();
    runtime
        .grant(
            &[Capability::CameraCapture],
            Instant::now() + WIDGET_LIFETIME,
        )
        .unwrap();
    runtime
        .mount_with(|_, _| {
            Ok(
                json!({"widgetVersion":1,"state":null,"view":{"text":"","actions":[
            {"id":"camera","label":"Photo","device":"client.camera.capture"}]}})
                .to_string(),
            )
        })
        .unwrap();
    let mut workspace = Workspace {
        active: Some(Active {
            runtime,
            lease: None,
            _installation: None,
        }),
        ..Default::default()
    };
    let active = Cell::new(true);
    let current = || {
        if active.get() {
            Ok(())
        } else {
            Err("account_session_expired")
        }
    };
    let mut session = NoNetwork::default();
    let mut account = Account::new(&mut session, "synthetic", &current, None, false);
    let action = json!({"operation":"action","widgetId":7,"revision":1,"action":"camera"});
    let mut handle = |value| {
        workspace.handle(
            serde_json::from_value(value).unwrap(),
            1,
            &mut account,
            Some((worker, Packages::Installed(worker))),
        )
    };
    let Outcome::View(request) = handle(action.clone()).unwrap() else {
        panic!("missing request")
    };
    let mut approval = action.clone();
    approval["device"] = json!({"request":request["request"],"result":{"status":"authorized"}});
    active.set(false);
    assert!(matches!(
        handle(approval.clone()),
        Err("account_session_expired")
    ));
    active.set(true);
    let Outcome::View(ready) = handle(approval.clone()).unwrap() else {
        panic!("missing authorization")
    };
    assert_eq!(ready["status"], "device_ready");
    assert_eq!(ready["request"], request["request"]);
    assert!(matches!(
        handle(json!({"operation":"close","widgetId":7})),
        Ok(Outcome::View(_))
    ));
    assert!(matches!(
        handle(approval),
        Ok(Outcome::Rejected("gui_widget_stale"))
    ));
}

#[test]
fn background_actions_require_a_live_grant_and_matching_lease() {
    let manifest = json!({"formatVersion":1,"apiVersion":1,"name":"dev.example.sync",
        "version":"0.1.1","target":"client","main":"plugin.js",
        "contributions":[{"type":"ui.navigation","label":"Test"},{"type":"ui.server-connection"}],
        "permissions":[
            {"capability":"client.account.invoke","required":true,"scope":"self","purpose":"Sync"},
            {"capability":"client.background.run","required":false,"scope":"self","purpose":"Sync in tray"},
            {"capability":"client.notification.show","required":false,"scope":"self","purpose":"Show activity"}]});
    let mut runtime = Runtime::new(
        Package::from_parts(&manifest.to_string(), "null".into()).unwrap(),
        Path::new("unused"),
        7,
        true,
    )
    .unwrap();
    runtime
        .grant(
            &[
                Capability::AccountInvoke,
                Capability::NotificationShow,
                Capability::BackgroundRun,
            ],
            Instant::now() + WIDGET_LIFETIME,
        )
        .unwrap();
    runtime
        .mount_with(|_, _| {
            Ok(json!({"widgetVersion":1,"state":null,"view":{
        "layout":"conversation","text":"","syncAction":"sync","notificationAction":"alert",
        "navigation":{"id":"select","label":"Chats","emptyText":"Empty","selected":null,"items":[]},
        "actions":[{"id":"alert","label":"Notify","device":"client.notification.show"},
                   {"id":"manual","label":"Click"}]
    }}).to_string())
        })
        .unwrap();
    let mut workspace = Workspace {
        active: Some(Active {
            runtime,
            lease: None,
            _installation: None,
        }),
        ..Default::default()
    };
    let mut session = NoNetwork::default();
    let mut account = Account::new(&mut session, "synthetic", &|| Ok(()), None, false);
    let mut send = |workspace: &mut Workspace<'_>, fields: Value| {
        let request = serde_json::from_value(fields).unwrap();
        workspace.handle(request, 1, &mut account, None).unwrap()
    };
    let alert =
        json!({"operation":"action","widgetId":7,"revision":1,"action":"alert","background":true});
    let refused = |outcome| {
        assert!(matches!(
            outcome,
            Outcome::Rejected("gui_background_denied")
        ))
    };
    refused(send(&mut workspace, alert.clone()));
    workspace.active.as_mut().unwrap().lease = Some(PluginLease {
        id: Zeroizing::new([1; 32]),
        background: false,
    });
    refused(send(&mut workspace, alert.clone()));
    workspace
        .active
        .as_mut()
        .unwrap()
        .lease
        .as_mut()
        .unwrap()
        .background = true;
    for (field, value) in [
        ("action", json!("manual")),
        ("revision", json!(2)),
        ("value", json!("text")),
    ] {
        let mut invalid = alert.clone();
        invalid[field] = value;
        refused(send(&mut workspace, invalid));
    }
    let Outcome::View(request) = send(&mut workspace, alert.clone()) else {
        panic!("missing request")
    };
    assert_eq!(request["status"], "device_request");
    let mut reply = alert.clone();
    reply["device"] = json!({"request":request["request"],"result":{"status":"authorized"}});
    reply.as_object_mut().unwrap().remove("background");
    let Outcome::View(rejected) = send(&mut workspace, reply.clone()) else {
        panic!("missing rejection")
    };
    assert_eq!(rejected["code"], "device_request_stale");
    let Outcome::View(request) = send(&mut workspace, alert.clone()) else {
        panic!("missing request")
    };
    reply["background"] = true.into();
    reply["device"]["request"] = request["request"].clone();
    let Outcome::View(ready) = send(&mut workspace, reply.clone()) else {
        panic!("missing authorization")
    };
    assert_eq!(ready["status"], "device_ready");
    workspace
        .active
        .as_mut()
        .unwrap()
        .runtime
        .host
        .decide(
            "dev.example.sync",
            Capability::BackgroundRun,
            super::super::Consent::Deny,
            std::time::Duration::ZERO,
        )
        .unwrap();
    reply["device"]["result"]["status"] = "ok".into();
    refused(send(&mut workspace, reply));
}
