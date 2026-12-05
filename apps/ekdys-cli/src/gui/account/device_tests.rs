use super::*;
use std::cell::Cell;

struct NoNetwork;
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
    fn close_plugin(&mut self, _: &[u8; 32], _: &[u8; 32]) -> Result<bool, &'static str> {
        panic!("no server connection exists")
    }
    fn call_plugin(
        &mut self,
        _: &[u8; 32],
        _: &[u8; 32],
        _: &str,
    ) -> Result<CallReply, &'static str> {
        panic!("device authorization must not send data to a server")
    }
}

#[test]
fn account_must_still_be_current_when_the_system_answers() {
    let manifest = json!({"formatVersion":1,"apiVersion":1,"id":"dev.example.camera",
            "publisher":"dev.example","version":"0.1.1","target":"client","entry":"plugin.js",
            "permissions":[{"capability":"host.echo","required":true,"scope":"self","purpose":"Show controls"},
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
            &[Capability::Echo, Capability::CameraCapture],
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
        windows: Default::default(),
        active: Some(Active {
            runtime,
            lease: None,
            _installation: None,
        }),
        decisions: None,
    };
    let active = Cell::new(true);
    let current = || {
        if active.get() {
            Ok(())
        } else {
            Err("account_session_expired")
        }
    };
    let mut session = NoNetwork;
    let mut account = Account::new(&mut session, "synthetic", &current, None);
    let action = json!({"operation":"action","widgetId":7,"revision":1,"action":"camera"});
    let mut handle = |value| {
        workspace.handle(
            serde_json::from_value(value).unwrap(),
            1,
            worker,
            &mut account,
            Packages::Installed(worker),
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
