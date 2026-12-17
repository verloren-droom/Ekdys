use super::*;
use ekdys_core::{Consent, Manifest, Permission};
use ekdys_storage::{Compression, Context, Limits, SealedKey};
use std::{
    cell::Cell,
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const PLUGIN: &str = "dev.ekdys.stored-media";
const RECORD: &str = "media:synthetic";
struct Fixture {
    directory: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "ekdys-stored-media-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        Self { directory }
    }
    fn path(&self) -> PathBuf {
        self.directory.join("records.enc")
    }
    fn store(&self, host: &Host) -> Store {
        let context = Context::new(
            [7; 16],
            PLUGIN,
            "subject:synthetic",
            Limits::new(4, 4 * MAX_INPUT as u64).unwrap(),
        )
        .unwrap();
        let root = Zeroizing::new([31; 32]);
        let sealed = SealedKey::generate(root.clone(), &context, 1).unwrap();
        let key = SealedKey::open(sealed.as_bytes(), &sealed.hash(), root, &context, 1).unwrap();
        Store::create(&self.path(), key, context, host).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).unwrap();
    }
}
fn allow(host: &mut Host, capability: Capability, consent: Consent) {
    host.decide(PLUGIN, capability, consent, Duration::from_secs(60))
        .unwrap();
}
fn host() -> Host {
    let mut manifest = Manifest::parse(include_str!(
        "../../../../tests/fixtures/plugins/probe-js/plugin.json"
    ))
    .unwrap();
    manifest.name = PLUGIN.into();
    manifest.permissions = [
        Capability::MediaDecode,
        Capability::StorageRead,
        Capability::StorageWrite,
    ]
    .into_iter()
    .map(|capability| Permission {
        capability,
        scope: "self".into(),
        required: false,
        purpose: "Synthetic bounded record preview".into(),
    })
    .collect();
    let mut host = Host::new().unwrap();
    host.install(manifest).unwrap();
    for capability in [
        Capability::MediaDecode,
        Capability::StorageRead,
        Capability::StorageWrite,
    ] {
        allow(&mut host, capability, Consent::Allow);
    }
    host.enable(PLUGIN).unwrap();
    host
}
fn write(store: &mut Store, host: &Host, expected: Option<u64>, bytes: &[u8]) -> u64 {
    store
        .begin_write(host, RECORD, expected, bytes, Compression::Disabled)
        .unwrap()
        .commit(host)
        .unwrap()
}
fn control<'a>(current: &'a dyn Fn() -> Result<(), &'static str>) -> DecodeControl<'a> {
    DecodeControl {
        deadline: Instant::now() + Duration::from_secs(15),
        current,
    }
}
fn runtime() -> MediaRuntime {
    crate::tests::runtime()
}

#[test]
fn exact_selection_dual_permissions_wrong_host_and_locked_storage_fail_closed() {
    for (id, revision) in [
        ("../secret", 1),
        ("https://invalid", 1),
        (RECORD, 0),
        (RECORD, u64::MAX),
    ] {
        assert_eq!(
            RecordSelection::new(id, revision).err().unwrap().code,
            "media_record_selection_invalid"
        );
    }
    let fixture = Fixture::new();
    let mut host = host();
    let mut store = fixture.store(&host);
    assert_eq!(
        write(&mut store, &host, None, b"synthetic-private-media"),
        1
    );
    let runtime = runtime();
    let valid = || Ok(());
    let control = control(&valid);
    let selected = RecordSelection::new(RECORD, 1).unwrap();
    let wrong = RecordSelection::new(RECORD, 2).unwrap();
    assert_eq!(
        runtime
            .preview_record(&mut store, &host, &wrong, Preview::RgbaFrame, &control)
            .unwrap_err()
            .code,
        "media_record_revision_conflict"
    );
    let missing = RecordSelection::new("media:missing", 1).unwrap();
    assert_eq!(
        runtime
            .preview_record(&mut store, &host, &missing, Preview::RgbaFrame, &control)
            .unwrap_err()
            .code,
        "media_record_missing"
    );
    allow(&mut host, Capability::MediaDecode, Consent::Deny);
    let error = runtime
        .preview_record(&mut store, &host, &selected, Preview::RgbaFrame, &control)
        .unwrap_err();
    assert_eq!(
        (error.code, error.stage),
        ("permission_denied", "authorize")
    );
    allow(&mut host, Capability::MediaDecode, Consent::Allow);
    allow(&mut host, Capability::StorageRead, Consent::Deny);
    let error = runtime
        .preview_record(&mut store, &host, &selected, Preview::RgbaFrame, &control)
        .unwrap_err();
    assert_eq!(
        (error.code, error.stage),
        ("permission_denied", "record_read")
    );
    allow(&mut host, Capability::StorageRead, Consent::Allow);
    let foreign = self::host();
    assert_eq!(
        runtime
            .preview_record(
                &mut store,
                &foreign,
                &selected,
                Preview::RgbaFrame,
                &control
            )
            .unwrap_err()
            .code,
        "storage_wrong_host"
    );
    let expired = DecodeControl {
        deadline: Instant::now(),
        current: &valid,
    };
    assert_eq!(
        runtime
            .preview_record(&mut store, &host, &selected, Preview::RgbaFrame, &expired)
            .unwrap_err()
            .code,
        "media_deadline_exceeded"
    );
    let cancelled = || Err("account_session_revoked");
    assert_eq!(
        runtime
            .preview_record(
                &mut store,
                &host,
                &selected,
                Preview::RgbaFrame,
                &self::control(&cancelled)
            )
            .unwrap_err()
            .code,
        "account_session_revoked"
    );
    #[cfg(not(target_os = "linux"))]
    assert_eq!(
        runtime
            .preview_record(&mut store, &host, &selected, Preview::RgbaFrame, &control)
            .unwrap_err()
            .code,
        "media_platform_unqualified"
    );
    store.lock().unwrap();
    assert_eq!(
        runtime
            .preview_record(&mut store, &host, &selected, Preview::RgbaFrame, &control)
            .unwrap_err()
            .code,
        "storage_locked"
    );
    store.close().unwrap();
}

#[test]
fn record_finish_keeps_prior_operation_failure_and_restoring_path_does_not_revive_owner() {
    let fixture = Fixture::new();
    let host = host();
    let mut store = fixture.store(&host);
    write(&mut store, &host, None, b"synthetic-private-media");
    let moved = fixture.directory.join("preserved.enc");
    let calls = Cell::new(0);
    let current = || {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            fs::rename(fixture.path(), &moved).unwrap();
            return Err("account_session_revoked");
        }
        Ok(())
    };
    let error = runtime()
        .preview_record(
            &mut store,
            &host,
            &RecordSelection::new(RECORD, 1).unwrap(),
            Preview::RgbaFrame,
            &control(&current),
        )
        .unwrap_err();
    assert_eq!(error.stage, "record_finish");
    assert_eq!(
        error.prior.as_ref().unwrap().code,
        "account_session_revoked"
    );
    assert!(!error.to_string().contains("synthetic-private-media"));
    fs::rename(&moved, fixture.path()).unwrap();
    assert_eq!(store.check_available(&host), Err("storage_unavailable"));
    store.close().unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[test]
#[ignore = "actual encrypted Store to isolated backend, independently pinned Linux reference"]
fn actual_linux_encrypted_record_formats_cancel_and_recovery() {
    let fixture = Fixture::new();
    let mut host = host();
    let mut store = fixture.store(&host);
    let runtime = runtime();
    let valid = || Ok(());
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("../../../../tests/fixtures/media/cases.json")).unwrap();
    let mut revision = None;
    for case in cases["cases"].as_array().unwrap() {
        let file = case["file"].as_str().unwrap();
        let input = fs::read(PathBuf::from("/fixtures").join(file)).unwrap();
        let version = write(&mut store, &host, revision, &input);
        revision = Some(version);
        let selected = RecordSelection::new(RECORD, version).unwrap();
        let profile = if case["kind"] == "video" {
            Preview::RgbaFrame
        } else {
            Preview::MonoPcm
        };
        let output = runtime
            .preview_record(&mut store, &host, &selected, profile, &control(&valid))
            .unwrap_or_else(|e| panic!("format={} {e}", case["name"]));
        assert_eq!(
            &*output,
            &fs::read(PathBuf::from("/expected").join(file)).unwrap(),
            "format={}",
            case["name"]
        );
    }
    let input = fs::read("/fixtures/png.bin").unwrap();
    let revision = write(&mut store, &host, revision, &input);
    let selected = RecordSelection::new(RECORD, revision).unwrap();
    assert_eq!(
        runtime
            .preview_record(
                &mut store,
                &host,
                &RecordSelection::new(RECORD, 1).unwrap(),
                Preview::RgbaFrame,
                &control(&valid)
            )
            .unwrap_err()
            .code,
        "media_record_revision_conflict"
    );
    let calls = Cell::new(0);
    let cancelled = || {
        calls.set(calls.get() + 1);
        if calls.get() >= 4 {
            Err("account_session_revoked")
        } else {
            Ok(())
        }
    };
    assert_eq!(
        runtime
            .preview_record(
                &mut store,
                &host,
                &selected,
                Preview::RgbaFrame,
                &control(&cancelled)
            )
            .unwrap_err()
            .code,
        "account_session_revoked"
    );
    allow(&mut host, Capability::StorageRead, Consent::Deny);
    assert_eq!(
        runtime
            .preview_record(
                &mut store,
                &host,
                &selected,
                Preview::RgbaFrame,
                &control(&valid)
            )
            .unwrap_err()
            .code,
        "permission_denied"
    );
    allow(&mut host, Capability::StorageRead, Consent::Allow);
    allow(&mut host, Capability::MediaDecode, Consent::Deny);
    assert_eq!(
        runtime
            .preview_record(
                &mut store,
                &host,
                &selected,
                Preview::RgbaFrame,
                &control(&valid)
            )
            .unwrap_err()
            .code,
        "permission_denied"
    );
    allow(&mut host, Capability::MediaDecode, Consent::Allow);
    assert_eq!(
        runtime
            .preview_record(
                &mut store,
                &host,
                &selected,
                Preview::RgbaFrame,
                &control(&valid)
            )
            .unwrap()
            .len(),
        16_384
    );
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, revision);
    assert_eq!(&*record.value, &input);
    store.close().unwrap();
    let ciphertext = fs::read(fixture.path()).unwrap();
    assert!(!ciphertext.starts_with(b"SQLite format 3"));
    assert!(!ciphertext.windows(32).any(|part| part == &input[..32]));
}
