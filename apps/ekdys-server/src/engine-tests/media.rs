//! Original Engine/Host/SQLCipher ownership; only the explicitly ignored journey
//! requires an independently selected real compute worker and media runtime.
use super::*;
use ekdys_media::{MediaError, MediaRuntime};
use ekdys_storage::{Compression, Context, Limits, SealedKey};
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf, sync::atomic::AtomicU64};
use zeroize::Zeroizing;

const PLUGIN: &str = "dev.test.media-selector";
const SELECTED: &str =
    r#"{"mediaVersion":1,"record":"media:synthetic","revision":"1","profile":"rgba"}"#;
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    engine: Engine,
    directory: PathBuf,
    calls: Arc<AtomicUsize>,
    output: Arc<Mutex<String>>,
    invalidated: Arc<AtomicBool>,
    invalidate_after_select: Arc<AtomicBool>,
}
impl Fixture {
    fn new(real: bool) -> Self {
        let app = admitted_package(
            include_str!("../../../../tests/fixtures/plugins/media-ts/plugin.json"),
            include_str!("../../../../tests/fixtures/plugins/media-ts/plugin.js"),
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let output = Arc::new(Mutex::new(SELECTED.to_owned()));
        let invalidated = Arc::new(AtomicBool::new(false));
        let invalidate_after_select = Arc::new(AtomicBool::new(false));
        let (count, selected, current, stale) = (
            calls.clone(),
            output.clone(),
            invalidated.clone(),
            invalidate_after_select.clone(),
        );
        let worker = real.then(|| {
            PathBuf::from(
                std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
                    .expect("explicit qualified compute worker"),
            )
        });
        let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancellation, report| {
            count.fetch_add(1, Ordering::SeqCst);
            let is_selection = parse_json(input).unwrap()["dataVersion"] == 1;
            let result = if let Some(worker) = &worker {
                let result = ekdys_executor::execute(
                    ekdys_executor::WorkerCommand::new(worker),
                    source,
                    input,
                    Duration::from_secs(1),
                    cancellation,
                    report,
                )
                .map_err(ServerError::from);
                assert!(report.cleanup_finished_us.is_some());
                result
            } else if is_selection {
                Ok(selected.lock().unwrap().clone())
            } else {
                Ok(json!({"eventVersion":1,"state":null,"view":{"inputBinding":"view","text":"Synthetic selector",
                    "input":{"id":"preview","label":"Preview","maxBytes":512},"items":[]},"events":[]}).to_string())
            };
            if is_selection && stale.load(Ordering::Acquire) {
                current.store(true, Ordering::Release);
            }
            result
        });
        let mut engine = crate::test_support::engine(
            app,
            None,
            Duration::from_secs(900),
            evaluate,
            crate::test_support::subject_ids(),
        )
        .unwrap();
        for capability in [
            Capability::StorageRead,
            Capability::StorageWrite,
            Capability::MediaDecode,
        ] {
            engine.approve_application(capability).unwrap();
        }
        let directory = std::env::temp_dir().join(format!(
            "ekdys-plugin-media-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let context = Context::new(
            [0x68; 16],
            PLUGIN,
            "media:synthetic",
            Limits::new(4, 262_144).unwrap(),
        )
        .unwrap();
        let root = Zeroizing::new([0x58; 32]); // public synthetic fixture only
        let sealed = SealedKey::generate(Zeroizing::new(*root), &context, 1).unwrap();
        let key = SealedKey::open(sealed.as_bytes(), &sealed.hash(), root, &context, 1).unwrap();
        engine
            .create_storage(&directory.join("records.db"), key, context)
            .unwrap();
        Self {
            engine,
            directory,
            calls,
            output,
            invalidated,
            invalidate_after_select,
        }
    }
    fn preview(&mut self, id: u64) -> Result<Zeroizing<Vec<u8>>, MediaError> {
        let closed = AtomicBool::new(false);
        let shutdown = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(5);
        let current = || {
            if self.invalidated.load(Ordering::Acquire) {
                Err("account_session_revoked")
            } else {
                Ok(())
            }
        };
        self.engine.preview_media(
            "subject:1",
            &request(id, "1", "rgba"),
            &runtime(),
            &RequestControl::new(&closed, deadline, &shutdown, deadline).with_commit(&current),
        )
    }
    fn write(&mut self, expected: Option<u64>, value: &[u8]) -> u64 {
        self.engine
            .write_storage("media:synthetic", expected, value, Compression::Disabled)
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let closed = self.engine.close_storage();
        let removed = fs::remove_dir_all(&self.directory);
        if !thread::panicking() {
            closed.unwrap();
            removed.unwrap();
        }
    }
}
fn runtime() -> MediaRuntime {
    MediaRuntime {
        worker: "/media-worker".into(),
        backend: "/backend".into(),
        backend_sha256: ekdys_core::encoding::parse_hex(
            "acc2221ca89bd85d2084d5087542c237d4f518e4e019a4673bab007096bd15c3",
        )
        .unwrap(),
    }
}
fn request(id: u64, revision: &str, profile: &str) -> String {
    json!({"version":1,"kind":"data","id":id,"revision":1,"inputRevision":1,"action":"preview",
        "value":json!({"revision":revision,"profile":profile}).to_string()})
    .to_string()
}

#[test]
fn authorization_precedes_selection_and_request_floor_is_shared() {
    let mut f = Fixture::new(false);
    let before = f.calls.load(Ordering::SeqCst);
    for (id, capability) in [(1, Capability::StorageRead), (2, Capability::MediaDecode)] {
        f.engine.revoke_application(capability).unwrap();
        assert_eq!(f.preview(id).unwrap_err().code, "permission_denied");
        assert_eq!(f.calls.load(Ordering::SeqCst), before);
        f.engine.approve_application(capability).unwrap();
    }
    assert_eq!(f.preview(2).unwrap_err().code, "request_repeated");
    let DispatchResult::Data(rejected) = f
        .engine
        .dispatch("subject:1", &request(2, "1", "rgba"))
        .unwrap()
    else {
        panic!("wrong dispatch domain");
    };
    assert_eq!(
        serde_json::to_value(rejected).unwrap()["code"],
        "request_repeated"
    );
    assert_eq!(f.preview(3).unwrap_err().code, "media_record_missing");
    assert_eq!(f.calls.load(Ordering::SeqCst), before + 1);
    assert_eq!((f.engine.revision(), f.engine.input_revision()), (1, 1));
}

#[test]
fn missing_identity_expired_parent_and_unknown_subject_do_not_execute_or_spend_ids() {
    let mut f = Fixture::new(false);
    let closed = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(5);
    let control = RequestControl::new(&closed, deadline, &shutdown, deadline);
    let raw = request(1, "1", "rgba");
    assert_eq!(
        f.engine
            .preview_media("subject:1", &raw, &runtime(), &control)
            .unwrap_err()
            .code,
        "request_current_unbound"
    );
    let current = || Ok(());
    let control = control.with_commit(&current);
    assert_eq!(
        f.engine
            .preview_media("unknown", &raw, &runtime(), &control)
            .unwrap_err()
            .code,
        "invalid_subject"
    );
    let expired =
        RequestControl::new(&closed, deadline, &shutdown, Instant::now()).with_commit(&current);
    assert_eq!(
        f.engine
            .preview_media("subject:1", &raw, &runtime(), &expired)
            .unwrap_err()
            .code,
        "request_expired"
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    assert_eq!(f.engine.request_floor("subject:1"), Ok(0));
    assert_eq!(f.preview(1).unwrap_err().code, "media_record_missing");
}

#[test]
fn strict_selection_exact_revision_and_store_source_are_rechecked() {
    let mut f = Fixture::new(false);
    let mut id = 0;
    for selected in [
        "null".to_owned(),
        "[]".to_owned(),
        " ".repeat(513),
        SELECTED.replace(
            "\"mediaVersion\":1",
            "\"mediaVersion\":1,\"mediaVersion\":1",
        ),
        SELECTED.replace("media:synthetic", "/tmp/image"),
        SELECTED.replace("\"1\"", "\"01\""),
        SELECTED.replace("\"1\"", "\"9223372036854775808\""),
        SELECTED.replace("rgba", "video"),
        SELECTED.replace("\"profile\"", "\"namespace\""),
    ] {
        *f.output.lock().unwrap() = selected;
        id += 1;
        let error = f.preview(id).unwrap_err();
        assert_eq!(
            (error.code, error.stage),
            ("media_plugin_selection_invalid", "plugin_select")
        );
    }
    *f.output.lock().unwrap() = SELECTED.into();
    assert_eq!(f.write(None, b"synthetic bytes"), 1);
    assert_eq!(f.write(Some(1), b"updated synthetic bytes"), 2);
    assert_eq!(
        f.preview(id + 1).unwrap_err().code,
        "media_record_revision_conflict"
    );
    fs::rename(
        f.directory.join("records.db"),
        f.directory.join("retained.db"),
    )
    .unwrap();
    let before = f.calls.load(Ordering::SeqCst);
    assert!(f.preview(id + 2).unwrap_err().code.starts_with("storage_"));
    assert_eq!(f.calls.load(Ordering::SeqCst), before + 1);
    assert!(f.preview(id + 3).unwrap_err().code.starts_with("storage_"));
    assert_eq!(f.calls.load(Ordering::SeqCst), before + 1);
}

#[test]
fn final_identity_failure_preserves_selection_error_and_new_requests_recover() {
    let mut f = Fixture::new(false);
    *f.output.lock().unwrap() = "{}".into();
    f.invalidate_after_select.store(true, Ordering::Release);
    let error = f.preview(1).unwrap_err();
    assert_eq!(
        (error.code, error.stage),
        ("account_session_revoked", "plugin_deliver")
    );
    assert_eq!(error.prior.unwrap().code, "media_plugin_selection_invalid");
    f.invalidate_after_select.store(false, Ordering::Release);
    f.invalidated.store(false, Ordering::Release);
    *f.output.lock().unwrap() = SELECTED.into();
    assert_eq!(f.preview(1).unwrap_err().code, "request_repeated");
    assert_eq!(f.preview(2).unwrap_err().code, "media_record_missing");
    assert_eq!(f.engine.revision(), 1);
}

#[test]
#[ignore = "explicit qualified compute worker; Linux also requires the pinned isolated media runtime"]
fn actual_sdk_selector_original_store_media_delivery_revocation_and_recovery() {
    let mut f = Fixture::new(true);
    #[cfg(target_os = "linux")]
    let values = [
        fs::read("/fixtures/png.bin").unwrap(),
        fs::read("/fixtures/flac.bin").unwrap(),
    ];
    #[cfg(not(target_os = "linux"))]
    let values = [b"synthetic PNG".to_vec(), b"synthetic FLAC".to_vec()];
    let mut revision = 0;
    let mut id = 0;
    for (value, profile, name) in [
        (values[0].as_slice(), "rgba", "png.bin"),
        (values[1].as_slice(), "pcm", "flac.bin"),
    ] {
        revision = f.write((revision != 0).then_some(revision), value);
        let closed = AtomicBool::new(false);
        let shutdown = AtomicBool::new(false);
        let current = || Ok(());
        for revoked in [false, true, false] {
            if revoked {
                f.engine
                    .revoke_application(Capability::MediaDecode)
                    .unwrap();
            } else {
                f.engine
                    .approve_application(Capability::MediaDecode)
                    .unwrap();
            }
            id += 1;
            let deadline = Instant::now() + Duration::from_secs(5);
            let result = f.engine.preview_media(
                "subject:1",
                &request(id, &revision.to_string(), profile),
                &runtime(),
                &RequestControl::new(&closed, deadline, &shutdown, deadline).with_commit(&current),
            );
            if revoked {
                assert_eq!(result.unwrap_err().code, "permission_denied");
                continue;
            }
            #[cfg(target_os = "linux")]
            assert_eq!(
                result.unwrap().as_slice(),
                fs::read(format!("/expected/{name}")).unwrap()
            );
            #[cfg(not(target_os = "linux"))]
            {
                let _ = name;
                assert_eq!(result.unwrap_err().code, "media_platform_unqualified");
            }
        }
    }
    f.invalidate_after_select.store(true, Ordering::Release);
    assert_eq!(
        f.preview(id + 1).unwrap_err().code,
        "account_session_revoked"
    );
    f.invalidate_after_select.store(false, Ordering::Release);
    f.invalidated.store(false, Ordering::Release);
    assert_eq!(
        f.preview(id + 2).unwrap_err().code,
        "media_record_revision_conflict"
    );
    assert_eq!(f.engine.revision(), 1);
}
