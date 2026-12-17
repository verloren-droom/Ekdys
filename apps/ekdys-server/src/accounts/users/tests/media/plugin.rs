use super::*;
use crate::{
    current::Authority,
    engine::{Engine, Evaluation},
};
use std::sync::atomic::AtomicUsize;

fn engine(
    directory: &Directory,
    user: &str,
    namespace: &str,
    selected: &'static str,
) -> (Engine, Arc<AtomicUsize>) {
    let package = crate::test_support::package(
        include_str!("../../../../../../../tests/fixtures/plugins/media-ts/plugin.json"),
        include_str!("../../../../../../../tests/fixtures/plugins/media-ts/plugin.js"),
    );
    let plugin = package.manifest().name.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let evaluate: Arc<Evaluation> = Arc::new(move |_, input, _, _| {
        let input: serde_json::Value = serde_json::from_str(input).unwrap();
        if input["dataVersion"] == 1 {
            observed.fetch_add(1, Ordering::SeqCst);
            Ok(selected.into())
        } else {
            Ok(serde_json::json!({"eventVersion":1,"state":null,"view":{"inputBinding":"view","text":"Synthetic selector",
                "input":{"id":"preview","label":"Preview","maxBytes":512},"items":[]},"events":[]}).to_string())
        }
    });
    let mut engine = crate::test_support::engine(
        package,
        None,
        Duration::from_secs(60),
        evaluate,
        [
            crate::subjects::account_subject(user).unwrap(),
            "subject:other".into(),
        ],
    )
    .unwrap();
    for cap in [
        Capability::StorageRead,
        Capability::StorageWrite,
        Capability::MediaDecode,
    ] {
        engine.approve_application(cap).unwrap();
    }
    let context =
        Context::new([7; 16], &plugin, namespace, Limits::new(4, 262144).unwrap()).unwrap();
    let root = Zeroizing::new([31; 32]);
    let sealed = SealedKey::generate(root.clone(), &context, 1).unwrap();
    let key = SealedKey::open(sealed.as_bytes(), &sealed.hash(), root, &context, 1).unwrap();
    let path = directory.0.join("plugin-store");
    DirBuilder::new().mode(0o700).create(&path).unwrap();
    engine
        .create_storage(&path.join("media.enc"), key, context)
        .unwrap();
    (engine, calls)
}

#[test]
fn plugin_preview_authenticates_then_checks_original_namespace_grants_and_selection() {
    const SELECTED: &str =
        r#"{"mediaVersion":1,"record":"image:one","revision":"1","profile":"rgba"}"#;
    for (namespace, denied, output, expected, calls_expected) in [
        (false, false, SELECTED, "account_media_namespace_denied", 0),
        (true, true, SELECTED, "permission_denied", 0),
        (true, false, "{}", "media_plugin_selection_invalid", 1),
        (true, false, SELECTED, "media_record_missing", 1),
    ] {
        let directory = Directory::new();
        let state = Directory::new();
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let (id, password) = activate(
            &mut owner,
            &mut Mail::new(),
            "plugin@example.test",
            &control,
        );
        let selected = owner.select_user(&id, &control).unwrap();
        let (mut engine, calls) = engine(
            &directory,
            &id,
            if namespace { &id } else { "user:other" },
            output,
        );
        if denied {
            engine.revoke_application(Capability::MediaDecode).unwrap();
        }
        let mut authority = Authority::initialize(
            &state.path(),
            owner.current_selection(&control).unwrap(),
            Zeroizing::new([0x58; 32]),
            &|| Ok(()),
        )
        .unwrap();
        let pki = Pki::new();
        super::super::current::serve_with(&mut authority, &pki, |client| {
            owner.bind_current_authority(client, &control).unwrap();
            let network = Control::new(Instant::now(), &|| false);
            let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
            let address = listener.local_addr().unwrap();
            std::thread::scope(|threads| {
                let client = threads.spawn(|| {
                    let request = protocol::PluginRequest::new(serde_json::json!({"version":1,"kind":"data","id":1,"revision":1,"inputRevision":1,"action":"preview","value":"rgba"}).to_string()).unwrap();
                    pki.pair(0,1,protocol::PLUGIN_SCOPE).converse(address,"peer.ekdys.test",&Control::new(Instant::now(), &|| false), |c| {
                        protocol::preview_plugin(c,&selected,secret(&password),&request)
                    })
                });
                let server = owner.serve_plugin_media_preview(
                    &listener,
                    pki.pair(1, 0, protocol::PLUGIN_SCOPE),
                    &selected,
                    PluginMediaAccess {
                        engine: &mut engine,
                        runtime: &runtime(),
                    },
                    &network,
                    &control,
                );
                assert_eq!(server.unwrap_err().code, expected);
                assert_eq!(
                    client.join().unwrap().unwrap().err().unwrap().code,
                    expected
                );
            });
            assert_eq!(calls.load(Ordering::SeqCst), calls_expected);
            assert_eq!(
                engine
                    .request_floor(&crate::subjects::account_subject(&id).unwrap())
                    .unwrap(),
                if namespace { 1 } else { 0 }
            );
        });
        engine.close_storage().unwrap();
        owner.close().unwrap();
        authority.close().unwrap();
    }
}
