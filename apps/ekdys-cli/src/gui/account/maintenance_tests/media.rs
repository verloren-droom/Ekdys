use super::*;
use crate::host::widget::TRANSFER_PAGE_BYTES;
use ekdys_core::{RESOURCE_BLOCK_BYTES, encoding::encode_hex};
use ring::digest::{SHA256, digest};

const VIDEO: &[u8] = include_bytes!("../../../../../../tests/fixtures/media/playback.mp4");
const SPAN: Option<(usize, usize)> = Some((4, 8));

fn snapshot() -> String {
    json!({"widgetVersion":1,"state":null,"view":{
        "text":"","media":{"resource":"video.mp4"},"actions":[{"id":"refresh","label":"Refresh"}]
    }})
    .to_string()
}

fn with_video(store: &DecisionsProbe, detached: bool) -> Workspace<'_> {
    let mut workspace = workspaces(store, 1);
    let other = &workspace.active.as_ref().unwrap().runtime;
    let mut manifest = serde_json::to_value(other.package.manifest()).unwrap();
    let hash = digest(&SHA256, VIDEO);
    manifest["name"] = "dev.example.video".into();
    manifest["resources"] = json!([{
        "name":"video.mp4","bytes":VIDEO.len(),"sha256":encode_hex(hash.as_ref())
    }]);
    manifest["resourcePacks"] = json!({
        "bytes":RESOURCE_BLOCK_BYTES,"indexSha256":encode_hex(digest(&SHA256, hash.as_ref()).as_ref())
    });
    let package = Package::read_with_resources(
        manifest.to_string(),
        |_| Ok("null".into()),
        |writer| {
            writer.receive("resources-0.bin", VIDEO.len(), |out| {
                out.copy_from_slice(VIDEO);
                Ok(())
            })
        },
        &|| Ok(()),
    )
    .unwrap();
    let mut runtime = Runtime::new(package, Path::new("unused"), 2, true).unwrap();
    runtime
        .grant(&other.selected, Instant::now() + WIDGET_LIFETIME)
        .unwrap();
    runtime.remembered = true;
    let mounted = runtime.mount_with(|_, _| Ok(snapshot())).unwrap();
    assert_eq!(
        mounted["view"]["media"],
        json!({"resource":"video.mp4","bytes":VIDEO.len()})
    );
    store
        .current
        .borrow_mut()
        .insert(*runtime.package.sha256(), runtime.selected.clone());
    let mut window = Active {
        runtime,
        lease: None,
        _installation: None,
    };
    if !detached {
        std::mem::swap(workspace.active.as_mut().unwrap(), &mut window);
    }
    workspace.windows.insert(window.runtime.id, window);
    workspace
}

fn video_window<'a, 'b>(workspace: &'a mut Workspace<'b>) -> &'a mut Active<'b> {
    workspace
        .windows
        .get_mut(&2)
        .or(workspace.active.as_mut())
        .unwrap()
}

fn read(revision: u64, span: Option<(usize, usize)>) -> Request {
    let mut request = json!({"operation":"media_read","widgetId":2,"revision":revision});
    if let Some((offset, length)) = span {
        request["range"] = json!({"offset":offset,"length":length});
    }
    serde_json::from_value(request).unwrap()
}

fn deliver(workspace: &mut Workspace<'_>, session: &mut NoNetwork, request: Request) -> Outcome {
    assert!(!workspace.is_attachment(&request));
    let mut account = Account::new(session, "synthetic", &|| Ok(()), None, false);
    workspace.handle(request, 3, &mut account, None).unwrap()
}

fn probe(workspace: &mut Workspace<'_>, session: &mut NoNetwork, revision: u64) {
    let request = read(revision, None);
    let Outcome::View(info) = deliver(workspace, session, request) else {
        panic!("authorized video metadata was rejected");
    };
    assert_eq!(
        info,
        json!({
            "status":"media_info","widgetId":2,"revision":revision,"audio":false,"width":128,"height":72
        })
    );
}

#[test]
fn only_valid_ranges_of_the_probed_revision_are_media_transfers() {
    for detached in [false, true] {
        let store = DecisionsProbe::default();
        let mut workspace = with_video(&store, detached);
        let mut session = NoNetwork::default();
        assert!(matches!(
            deliver(&mut workspace, &mut session, read(1, SPAN)),
            Outcome::Rejected("media_not_ready")
        ));
        probe(&mut workspace, &mut session, 1);
        let other = serde_json::from_value(json!({
            "operation":"media_read","widgetId":1,"revision":1,"range":{"offset":4,"length":8}
        }))
        .unwrap();
        assert!(matches!(
            deliver(&mut workspace, &mut session, other),
            Outcome::Rejected("gui_widget_stale")
        ));
        for span in [(0, 0), (0, TRANSFER_PAGE_BYTES + 1), (VIDEO.len() - 1, 2)] {
            let request = read(1, Some(span));
            assert!(matches!(
                deliver(&mut workspace, &mut session, request),
                Outcome::Rejected("package_resource_range")
            ));
        }
        let request = read(1, SPAN);
        let Outcome::View(reply) = deliver(&mut workspace, &mut session, request) else {
            panic!("authorized video bytes were rejected");
        };
        assert_eq!(
            reply,
            json!({
                "status":"media_data","widgetId":2,"revision":1,"value":data_encoding::BASE64.encode(&VIDEO[4..12])
            })
        );

        // The same resource in a newer revision must be inspected again.
        let refresh =
            serde_json::from_value(json!({"widgetId":2,"revision":1,"action":"refresh"})).unwrap();
        let updated = video_window(&mut workspace)
            .runtime
            .action_with(refresh, |_, _| Ok(snapshot()))
            .unwrap();
        assert_eq!(updated["revision"], 2);
        for span in [None, SPAN] {
            let stale = read(1, span);
            assert!(matches!(
                deliver(&mut workspace, &mut session, stale),
                Outcome::Rejected("gui_widget_stale")
            ));
        }
        probe(&mut workspace, &mut session, 2);
        let last_page = read(
            2,
            Some((VIDEO.len() - TRANSFER_PAGE_BYTES, TRANSFER_PAGE_BYTES)),
        );
        assert!(matches!(deliver(&mut workspace, &mut session, last_page),
            Outcome::View(reply) if reply["status"] == "media_data" && reply["revision"] == 2));
    }
}

#[test]
fn revocation_before_media_delivery_releases_only_the_target_window() {
    for detached in [false, true] {
        for span in [None, SPAN] {
            let store = DecisionsProbe::default();
            let mut workspace = with_video(&store, detached);
            let mut session = NoNetwork::default();
            if span.is_some() {
                probe(&mut workspace, &mut session, 1);
            }
            let target = video_window(&mut workspace);
            expect_release(target, &mut session);
            store
                .revoke_after_read
                .set(Some(*target.runtime.package.sha256()));
            let before = store.reads.get();
            let request = read(1, span);
            assert!(matches!(
                deliver(&mut workspace, &mut session, request),
                Outcome::Rejected("gui_permission_state_changed")
            ));
            assert_eq!(store.reads.get(), before + 2);
            assert!(session.expected_close.is_none());
            assert!(workspace.find(2).is_none());
            assert!(matches!(
                deliver(&mut workspace, &mut session, read(1, SPAN)),
                Outcome::Rejected("gui_widget_stale")
            ));
            assert!(matches!(notify(&mut workspace, &mut session, 1),
                Outcome::View(reply) if reply["status"] == "device_request"));
        }
    }
}
