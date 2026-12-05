use super::*;
use std::{
    fs::{self, DirBuilder},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-private-file-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("private file directory creation failed: {error}"),
            }
        }
    }

    fn target(&self) -> Target {
        Target::open(&self.0.join("record.enc"), Role::ProviderRecord).unwrap()
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            result.expect("private file directory cleanup failed");
        }
    }
}

#[test]
fn directory_lease_ends_with_its_owner_even_while_a_duplicate_descriptor_stays_open() {
    let directory = Directory::new();
    let owner = directory.target();
    owner.lock().unwrap();
    // A duplicate retains the same open file description, as an inherited
    // descriptor can during parallel process creation. No process timing is
    // needed to keep that description alive after the original owner exits.
    let duplicate = owner.directory.try_clone().unwrap();
    let contender = directory.target();
    assert_eq!(contender.lock(), Err("provider_record_busy"));
    drop(contender);
    let contender = directory.target();
    assert_eq!(contender.lock(), Err("provider_record_busy"));
    drop(contender);

    // A failed contender must not release another owner; the actual owner
    // must release its lease without waiting for the duplicate to close.
    drop(owner);
    let replacement = directory.target();
    replacement.lock().unwrap();
    drop(duplicate);
    let contender = directory.target();
    assert_eq!(contender.lock(), Err("provider_record_busy"));
    drop(contender);
    let contender = directory.target();
    assert_eq!(contender.lock(), Err("provider_record_busy"));
    drop(contender);

    drop(replacement);
    let fresh = directory.target();
    fresh.lock().unwrap();
    drop(fresh);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
}

#[test]
fn create_only_final_check_runs_after_preparation_and_refusal_cleans_its_candidate() {
    let directory = Directory::new();
    let target = directory.target();
    target.lock().unwrap();
    assert_eq!(
        target.create_checked(b"synthetic", &|| {
            assert!(!target.exists()?);
            assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
            Err("synthetic_cancelled")
        }),
        Err("synthetic_cancelled")
    );
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
    target.create_checked(b"legal", &|| Ok(())).unwrap();
    assert_eq!(target.read().unwrap().1, "legal");
    assert_eq!(target.create(b"replace"), Err("provider_record_exists"));
    assert_eq!(target.read().unwrap().1, "legal");
}

#[test]
fn replacement_control_refusal_preserves_source_and_cleans_only_its_candidate() {
    let directory = Directory::new();
    let target = directory.target();
    target.lock().unwrap();
    target.create(b"original").unwrap();
    let original = fs::metadata(directory.0.join("record.enc")).unwrap();
    for error in ["system_credentials_cancelled", "system_credentials_timeout"] {
        assert_eq!(
            target.replace_checked(b"cancelled candidate", &|| {
                assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
                assert_eq!(target.read()?.1, "original");
                Err(error)
            }),
            Err(error)
        );
        assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
        assert_eq!(target.read().unwrap().1, "original");
        assert_eq!(
            fs::metadata(directory.0.join("record.enc")).unwrap().ino(),
            original.ino()
        );
    }
    target.replace_checked(b"fresh legal", &|| Ok(())).unwrap();
    assert_eq!(target.read().unwrap().1, "fresh legal");
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
}
