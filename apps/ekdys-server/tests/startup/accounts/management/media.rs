//! Exact policy choices through the production private terminal and SQLCipher.
use super::*;
use ekdys_core::{Capability, Consent, Host};
use ekdys_server::bootstrap::storage::{StorageReference, StorageReferencePlan};
use ekdys_storage::{Compression, Context, Limits, Store};

#[test]
#[ignore = "additional private media terminal journey; run explicitly with media after the original native storage plan"]
fn administrator_media_terminal_rejects_bad_selections_and_commits_grant_revoke_recovery() {
    let admin = Directory::new();
    let credentials = administrator(&admin);
    let users = Directory::new();
    let current = devices::fixture(&users);
    // An already pinned reference package is sufficient for policy selection;
    // it has no MediaDecode grant, and the terminal must never run its JS.
    let package_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/storage-js");
    let package = ekdys_package::Package::read(&package_path).unwrap();
    let reference_directory = Directory::new();
    let storage_directory = Directory::new();
    let context = Context::new(
        [31; 16],
        &package.manifest().name,
        "media:terminal",
        Limits::new(4, 262144).unwrap(),
    )
    .unwrap();
    let plan = StorageReferencePlan::new(&storage_directory.path(), context, 1).unwrap();
    let reference_hash = plan
        .create(
            &reference_directory.path(),
            zeroize::Zeroizing::new([31; 32]),
        )
        .unwrap();
    let reference = StorageReference::load(
        &reference_directory.path(),
        &reference_hash,
        &package.manifest().name,
    )
    .unwrap();
    let mut host = Host::new().unwrap();
    host.install(package.manifest().clone()).unwrap();
    for capability in [Capability::AppHandle, Capability::StorageWrite] {
        host.decide(
            &package.manifest().name,
            capability,
            Consent::Allow,
            Duration::from_secs(60),
        )
        .unwrap();
    }
    host.enable(&package.manifest().name).unwrap();
    let mut store = Store::create(
        reference.database_path(),
        reference.unseal(zeroize::Zeroizing::new([31; 32])).unwrap(),
        reference.context().clone(),
        &host,
    )
    .unwrap();
    let record = b"synthetic-private-media-body";
    store
        .begin_write(
            &host,
            "media:synthetic",
            None,
            record,
            Compression::Disabled,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    store.close().unwrap();
    drop(store);
    drop(reference);
    let private_reference = Directory::new();
    let private_storage = Directory::new();
    let private_context = Context::new(
        [32; 16],
        &package.manifest().name,
        current["id"].as_str().unwrap(),
        Limits::new(4, 262144).unwrap(),
    )
    .unwrap();
    let private_hash = StorageReferencePlan::new(&private_storage.path(), private_context, 1)
        .unwrap()
        .create(&private_reference.path(), zeroize::Zeroizing::new([32; 32]))
        .unwrap();
    let archive = Directory::new();
    let input = zeroize::Zeroizing::new(
        serde_json::to_vec(&serde_json::json!({
            "adminRoot":hex(&[13;32]),"userRoot":hex(&[7;32]),"storageRoot":hex(&[31;32]),
            "deployment":"a".repeat(64),"adminHash":credentials["recordHash"],
            "adminPassword":credentials["password"],"userHash":current["recordHash"],
            "userId":current["id"],"userPassword":current["password"],
            "package":package_path,"packageHash":hex(package.sha256()),
            "reference":reference_directory.path(),"referenceHash":reference_hash,
        "privateReference":private_reference.path(),"privateReferenceHash":private_hash,
            "store":storage_directory.path(),"plugin":package.manifest().name,"storeId":hex(&[31;16]),"archive":archive.path(),
        }))
        .unwrap(),
    );
    let mut command = terminal_driver("tests.integration.account.media_permission");
    command
        .arg(env!("CARGO_BIN_EXE_ekdys-server"))
        .arg(admin.path())
        .arg(users.path())
        .stdin(Stdio::piped());
    let mut child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    child.take_stdin().unwrap().write_all(&input).unwrap();
    let (out, timed_out) = child.finish(Duration::from_secs(45)).unwrap();
    assert!(
        !timed_out && out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"private media policy/history: 12 policy scenarios, 6 history operations and 5 current queries passed; no body delivered\n");
    assert!(!private_storage.path().exists());
    assert!(
        !fs::read(storage_directory.path())
            .unwrap()
            .windows(record.len())
            .any(|w| w == record)
    );
}
