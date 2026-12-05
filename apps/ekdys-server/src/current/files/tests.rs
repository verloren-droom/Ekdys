use super::*;
use crate::{
    current::Authority,
    private_file::Target,
    test_support::{
        current::{serve_with, serve_with_fault},
        peer_pki::Pki,
    },
};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use zeroize::Zeroizing;
struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ekdys-control-files-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }
    fn path(&self) -> PathBuf {
        self.0.join("record")
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn manifest(path: PathBuf, role: Role, raw: Option<&[u8]>) -> Manifest {
    Manifest {
        version: 1,
        files: vec![FileSelection {
            path,
            role,
            hash: raw.map(|raw| encode_hex(digest(&SHA256, raw).as_ref())),
        }],
    }
}
fn prepare(manifest: &Manifest) -> Files {
    Files::prepare(
        &"a".repeat(64),
        1,
        &encode_hex(&manifest_hash(manifest).unwrap()),
        &serde_json::to_vec(manifest).unwrap(),
        Instant::now() + Duration::from_secs(15),
    )
    .unwrap()
}
#[test]
fn every_selected_control_role_uses_original_writer_and_rejects_unselected_files() {
    let pki = Pki::new();
    // These variable-length roles use the same authenticated domain owners in
    // production. This boundary test checks exact raw ciphertext selection only.
    for role in [
        Role::Configuration,
        Role::Checkpoint,
        Role::AuthorizationState,
        Role::AuthorizationArchive,
        Role::StartupCredentials,
        Role::ProviderRecord,
    ] {
        let directory = Directory::new();
        let state = Directory::new();
        let files = prepare(&manifest(directory.path(), role, None));
        let mut authority = Authority::initialize(
            &state.path(),
            files.selection().unwrap(),
            Zeroizing::new([61; 32]),
            &|| Ok(()),
        )
        .unwrap();
        serve_with(&mut authority, &pki, |client| {
            files.bind(client).unwrap();
            files
                .run(|| {
                    let target = Target::open(&directory.path(), role).unwrap();
                    target.lock().unwrap();
                    assert!(!target.exists().unwrap());
                    target.create(b"synthetic-ciphertext").unwrap();
                    assert_eq!(target.read().unwrap().1, "synthetic-ciphertext");
                    // The original pre-rename callback may re-read its own target.
                    target
                        .replace_checked(b"successor-ciphertext", &|| target.read().map(|_| ()))
                        .unwrap();
                    assert_eq!(target.read().unwrap().1, "successor-ciphertext");
                    assert_eq!(
                        Target::open(&directory.0.join("unselected"), role).err(),
                        Some("current_file_unselected")
                    );
                    target.release().unwrap();
                })
                .unwrap();
        });
        assert_eq!(authority.state().unwrap().selection.revision, 3);
        authority.close().unwrap();
        assert!(active().is_none());
    }
}
#[test]
fn local_rollback_and_unknown_completion_cannot_revive_a_control_scope() {
    for lost in [false, true] {
        let directory = Directory::new();
        let state = Directory::new();
        fs::write(directory.path(), b"before").unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
        let files = prepare(&manifest(
            directory.path(),
            Role::Configuration,
            Some(b"before"),
        ));
        let mut authority = Authority::initialize(
            &state.path(),
            files.selection().unwrap(),
            Zeroizing::new([62; 32]),
            &|| Ok(()),
        )
        .unwrap();
        serve_with_fault(&mut authority, &Pki::new(), lost, |client| {
            files.bind(client).unwrap();
            files
                .run(|| {
                    let target = Target::open(&directory.path(), Role::Configuration).unwrap();
                    target.lock().unwrap();
                    let result = target.replace(b"after");
                    if lost {
                        assert_eq!(result, Err("current_files_unknown"));
                        assert_eq!(files.check(), Err("current_files_retired"));
                    } else {
                        result.unwrap();
                        fs::write(directory.path(), b"before").unwrap();
                        assert_eq!(target.read().err(), Some("current_file_mismatch"));
                        fs::write(directory.path(), b"after").unwrap();
                        assert_eq!(target.read().err(), Some("current_files_retired"));
                    }
                    target.release().unwrap();
                })
                .unwrap();
        });
        assert_eq!(fs::read(directory.path()).unwrap(), b"after");
        assert_eq!(authority.state().unwrap().selection.revision, 2);
        authority.close().unwrap();
    }
}
#[test]
fn stale_manifest_and_scope_substitution_are_rejected_before_domain_work() {
    let directory = Directory::new();
    let state = Directory::new();
    let manifest = manifest(directory.path(), Role::Configuration, None);
    let files = prepare(&manifest);
    let stale = prepare(&manifest);
    let mut authority = Authority::initialize(
        &state.path(),
        files.selection().unwrap(),
        Zeroizing::new([63; 32]),
        &|| Ok(()),
    )
    .unwrap();
    serve_with(&mut authority, &Pki::new(), |client| {
        assert_eq!(stale.bind(client), Err("current_rejected"));
        assert_eq!(
            stale.run(|| panic!("stale scope executed")).err(),
            Some("current_files_retired")
        );
    });
    serve_with(&mut authority, &Pki::new(), |client| {
        files.bind(client).unwrap();
        files
            .run(|| {
                assert_eq!(
                    files.run(|| panic!("nested scope executed")).err(),
                    Some("current_scope_already_active")
                )
            })
            .unwrap();
    });
    authority.close().unwrap();
}

#[test]
fn unreadable_selected_file_retires_scope_even_after_permissions_are_restored() {
    let directory = Directory::new();
    let state = Directory::new();
    fs::write(directory.path(), b"selected").unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    let files = prepare(&manifest(
        directory.path(),
        Role::Configuration,
        Some(b"selected"),
    ));
    let mut authority = Authority::initialize(
        &state.path(),
        files.selection().unwrap(),
        Zeroizing::new([64; 32]),
        &|| Ok(()),
    )
    .unwrap();
    serve_with(&mut authority, &Pki::new(), |client| {
        files.bind(client).unwrap();
        files
            .run(|| {
                let target = Target::open(&directory.path(), Role::Configuration).unwrap();
                fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
                assert!(target.read().is_err());
                fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
                assert_eq!(target.read().err(), Some("current_files_retired"));
            })
            .unwrap();
    });
    authority.close().unwrap();
}

#[test]
fn restart_follows_only_the_selected_authorization_change() {
    let dir = Directory::new();
    let mut original = manifest(dir.path(), Role::AuthorizationState, Some(b"first-state"));
    original
        .files
        .extend(manifest(dir.0.join("config"), Role::Configuration, Some(b"config")).files);
    let expected = encode_hex(&manifest_hash(&original).unwrap());
    let first = original.files[0].hash.clone().unwrap();
    original.files[0].hash = Some("b".repeat(64));
    let receipt = |m: &Manifest| serde_json::json!({"manifest":m,"hash":encode_hex(&manifest_hash(m).unwrap())});
    assert_eq!(
        confirmed_authorization_hash(&receipt(&original), &expected, &dir.path(), &first),
        Some("b".repeat(64))
    );
    assert_eq!(
        confirmed_authorization_hash(
            &receipt(&original),
            &expected,
            &dir.0.join("config"),
            &first
        ),
        None
    );
    original.files[1].hash = Some("c".repeat(64));
    assert_eq!(
        confirmed_authorization_hash(&receipt(&original), &expected, &dir.path(), &first),
        None
    );
}
