use super::*;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const SAMPLE_MANIFEST: &str =
    include_str!("../../../../tests/fixtures/plugins/probe-js/plugin.json");
const SAMPLE_SOURCE: &str = include_str!("../../../../tests/fixtures/plugins/probe-js/plugin.js");

// Unit checks isolate host authorization/commit behavior. The actual child
// executable is covered separately by tests/worker_process.rs and CLI probes.
fn execute_in_vm(
    host: &Host,
    manifest: &Manifest,
    source: &str,
    input: &str,
    requested: Capability,
) -> Result<Value, CallError> {
    execute_authorized(host, &manifest.name, requested, || {
        ekdys_runtime::evaluate(
            ekdys_runtime_quickjs::evaluate,
            source,
            input,
            ekdys_runtime::Limits {
                memory_bytes: 8 * 1024 * 1024,
                stack_bytes: 256 * 1024,
                timeout: Duration::from_millis(100),
                max_source_bytes: ekdys_executor::MAX_SOURCE_BYTES,
                max_input_bytes: ekdys_core::MAX_JSON_BYTES,
                max_output_bytes: ekdys_core::MAX_JSON_BYTES,
            },
        )
        .map_err(|error| error.code().into())
    })
}

struct TestPackage(PathBuf);

impl TestPackage {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let package = loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-package-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => break Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("test directory creation failed: {error}"),
            }
        };
        fs::write(package.0.join("plugin.json"), SAMPLE_MANIFEST).unwrap();
        fs::write(package.0.join("plugin.js"), SAMPLE_SOURCE).unwrap();
        package
    }
}

impl Drop for TestPackage {
    fn drop(&mut self) {
        // Never panic during unwinding; this directory is owned by this fixture.
        let cleanup = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            cleanup.expect("test directory cleanup failed");
        }
    }
}

#[test]
fn consent_requires_complete_explicit_yes_and_defaults_to_denial() {
    assert_eq!(confirmation(b"y\n"), Ok(true));
    for reply in [&b""[..], b"y", b"\n", b"yes\n", b"n\n", b"true\n"] {
        assert_eq!(confirmation(reply), Ok(false));
    }
    for length in [MAX_CONFIRMATION_BYTES, MAX_CONFIRMATION_BYTES + 1] {
        assert_eq!(
            confirmation(&vec![b'y'; length]),
            Err("confirmation_too_long")
        );
    }
    assert_eq!(confirmation(b"\xff\n"), Err("confirmation_invalid"));
    let mut boundary = [b' '; 128];
    boundary[0] = b'y';
    boundary[127] = b'\n';
    assert_eq!(confirmation(&boundary), Ok(true));
    assert_eq!(confirmation(b"y\nn\n"), Ok(false));
    assert_eq!(confirmation(b"Y\r\n"), Ok(true));
}

#[test]
fn permission_display_escapes_declared_formatting_characters() {
    let mut permission = Manifest::parse(SAMPLE_MANIFEST)
        .unwrap()
        .permissions
        .remove(0);
    permission.purpose = "中文 \u{202e} optional \u{2028} text".into();
    let question = permission_question(&permission);
    assert!(question.contains("中文"));
    assert!(question.contains("\\u{202e}"));
    assert!(question.contains("\\u{2028}"));
    assert!(!question.contains('\u{202e}'));
    assert!(!question.contains('\u{2028}'));
}

fn sample() -> (Host, Manifest) {
    let manifest = Manifest::parse(SAMPLE_MANIFEST).unwrap();
    let mut host = Host::new().unwrap();
    host.install(manifest.clone()).unwrap();
    host.decide(
        &manifest.name,
        Capability::Echo,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    host.enable(&manifest.name).unwrap();
    (host, manifest)
}

#[test]
fn first_party_js_runs_through_authorization_and_result_commit() {
    let (host, manifest) = sample();
    let source = SAMPLE_SOURCE;
    assert_eq!(
        execute_in_vm(
            &host,
            &manifest,
            source,
            r#"{"value":"probe"}"#,
            Capability::Echo
        )
        .unwrap(),
        serde_json::json!({"value":"probe"})
    );
}

#[test]
fn forged_confirmation_and_changed_capability_do_not_authorize() {
    let (host, manifest) = sample();
    assert_eq!(
        execute_in_vm(&host, &manifest, SAMPLE_SOURCE, "true", Capability::Echo),
        Ok(serde_json::json!(true))
    );
    for (source, expected) in [
        (
            "globalThis.handle = x => ({capability:'host.status',payload:x});",
            "capability_changed",
        ),
        (
            "globalThis.handle = x => ({capability:'host.echo',payload:x,confirmed:true});",
            "invalid_action",
        ),
        (
            "globalThis.handle = x => ({capability:'host.echo'});",
            "invalid_action",
        ),
        (
            "globalThis.handle = x => ({capability:{'host.echo':null},payload:x});",
            "invalid_action",
        ),
    ] {
        assert_eq!(
            execute_in_vm(&host, &manifest, source, "null", Capability::Echo),
            Err(expected.into())
        );
        assert_eq!(
            execute_in_vm(&host, &manifest, SAMPLE_SOURCE, "true", Capability::Echo),
            Ok(serde_json::json!(true))
        );
    }
}

#[test]
fn shared_action_boundary_checks_raw_adapter_output_and_recovers() {
    let (host, manifest) = sample();
    let empty = r#"{"capability":"host.echo","payload":""}"#;
    let exact = empty.replace(
        "\"payload\":\"\"",
        &format!(
            "\"payload\":\"{}\"",
            "x".repeat(ekdys_core::MAX_JSON_BYTES - empty.len())
        ),
    );
    assert_eq!(exact.len(), ekdys_core::MAX_JSON_BYTES);
    for output in [
        r#"{"capability":"host.echo","payload":{"same":1,"same":2}}"#.into(),
        r#"{"capability":"host.echo","payload":9007199254740992}"#.into(),
        r#"{"capability":"host.echo","payload":"\ud800"}"#.into(),
        format!(
            r#"{{"capability":"host.echo","payload":{}0{}}}"#,
            "[".repeat(ekdys_core::MAX_JSON_DEPTH),
            "]".repeat(ekdys_core::MAX_JSON_DEPTH)
        ),
        format!("{exact} "),
    ] {
        assert_eq!(
            execute_authorized(&host, &manifest.name, Capability::Echo, || Ok(output)),
            Err("invalid_action".into())
        );
    }
    let payload =
        execute_authorized(&host, &manifest.name, Capability::Echo, || Ok(exact)).unwrap();
    assert_eq!(
        payload.as_str().unwrap().len(),
        ekdys_core::MAX_JSON_BYTES - empty.len()
    );
}

#[test]
fn changed_fixture_bytes_cannot_receive_automatic_test_consent() {
    let files = TestPackage::new();
    let snapshot = Package::read(&files.0).unwrap();
    fs::write(
        files.0.join("plugin.js"),
        "globalThis.handle = input => ({capability:'host.echo',payload:'changed'});",
    )
    .unwrap();
    let changed = Package::read(&files.0).unwrap();
    assert_ne!(snapshot.sha256(), changed.sha256());
    assert_eq!(
        run_fixture(&files.0),
        Err("package_reference_mismatch".into())
    );

    let mut host = Host::new().unwrap();
    host.install(snapshot.manifest().clone()).unwrap();
    assert_eq!(
        host.enable(&snapshot.manifest().name),
        Err(ekdys_core::HostError::PermissionDenied)
    );
    assert_eq!(
        execute_in_vm(
            &host,
            snapshot.manifest(),
            snapshot.source(),
            "null",
            Capability::Echo,
        ),
        Err("plugin_disabled".into())
    );
    approve_fixture(&mut host, snapshot.manifest()).unwrap();
    host.enable(&snapshot.manifest().name).unwrap();
    assert_eq!(
        execute_in_vm(
            &host,
            snapshot.manifest(),
            snapshot.source(),
            r#"{"value":"original snapshot"}"#,
            Capability::Echo,
        ),
        Ok(serde_json::json!({"value":"original snapshot"}))
    );

    fs::write(files.0.join("plugin.js"), SAMPLE_SOURCE).unwrap();
    let mut changed_manifest: Value = serde_json::from_str(SAMPLE_MANIFEST).unwrap();
    changed_manifest["permissions"][0]["purpose"] = "Unreviewed declared purpose".into();
    fs::write(files.0.join("plugin.json"), changed_manifest.to_string()).unwrap();
    let changed = Package::read(&files.0).unwrap();
    assert_ne!(snapshot.sha256(), changed.sha256());
    fs::write(files.0.join("plugin.json"), SAMPLE_MANIFEST).unwrap();
    let restored = Package::read(&files.0).unwrap();
    drop(files); // Loaded snapshots own their bytes independently of disk.
    host.uninstall(&snapshot.manifest().name).unwrap();
    host.install(restored.manifest().clone()).unwrap();
    assert_eq!(
        host.enable(&restored.manifest().name),
        Err(ekdys_core::HostError::PermissionDenied)
    );
    assert_eq!(
        execute_in_vm(
            &host,
            restored.manifest(),
            restored.source(),
            "null",
            Capability::Echo,
        ),
        Err("plugin_disabled".into())
    );
    approve_fixture(&mut host, restored.manifest()).unwrap();
    host.enable(&restored.manifest().name).unwrap();
    assert_eq!(
        execute_in_vm(
            &host,
            restored.manifest(),
            restored.source(),
            r#"{"value":"restored package"}"#,
            Capability::Echo,
        ),
        Ok(serde_json::json!({"value":"restored package"}))
    );
}

#[test]
fn revoked_plugin_is_rejected_before_source_evaluation() {
    let (mut host, manifest) = sample();
    host.disable(&manifest.name).unwrap();
    assert_eq!(
        execute_in_vm(
            &host,
            &manifest,
            "while (true) {}",
            "null",
            Capability::Echo
        ),
        Err("plugin_disabled".into())
    );
}

#[test]
fn status_provider_requires_its_own_ticket_and_returns_only_own_state() {
    let (mut host, manifest) = sample();
    let source = "globalThis.handle = x => ({capability:'host.status',payload:null});";
    assert_eq!(
        execute_in_vm(&host, &manifest, source, "null", Capability::Status),
        Err("permission_denied".into())
    );
    host.decide(
        &manifest.name,
        Capability::Status,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(
        execute_in_vm(&host, &manifest, source, "null", Capability::Status).unwrap(),
        serde_json::json!({"id":manifest.name,"state":"enabled"})
    );
}

#[test]
fn cli_refuses_noninteractive_consent() {
    if !io::stdin().is_terminal() {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/probe-js");
        assert_eq!(
            run_local(&root, None),
            Err("interactive_consent_required".into())
        );
    }
}
