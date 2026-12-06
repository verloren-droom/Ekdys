use super::*;
use crate::release::tests::signed;
use std::{
    fs::{self, Permissions},
    os::unix::fs::{PermissionsExt, symlink},
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(1);
struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "ekdys-update-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, Permissions::from_mode(0o700)).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn release(n: u64) -> (Release, String) {
    let (raw, sig, key) = signed(n);
    (Release::verify(&raw, &sig, &key, true).unwrap(), key)
}
#[test]
fn atomic_selection_preserves_old_version_and_blocks_running_or_stale_instances() {
    let f = Fixture::new();
    let (first, key) = release(1);
    let i = Installation::open(&f.0, true).unwrap();
    assert!(i.current(&key, &|| Ok(())).unwrap().is_none());
    i.prepare(&first, &mut |_| Ok(b"test".to_vec()), &|| Ok(()))
        .unwrap();
    i.activate(&first, "none", &|| Ok(())).unwrap();
    i.finish(Ok(()), true).unwrap();
    let running = Running::at(&f.0.join(first.hash()).join("ekdys-cli")).unwrap();
    assert_eq!(
        Installation::open(&f.0, true).err(),
        Some("update_installation_busy")
    );
    let check = Installation::open(&f.0, false).unwrap();
    assert_eq!(
        check.current(&key, &|| Ok(())).unwrap().unwrap().hash(),
        first.hash()
    );
    check.finish(Ok(()), false).unwrap();
    running.finish(Ok(())).unwrap();
    let (second, _) = release(2);
    let i = Installation::open(&f.0, true).unwrap();
    i.prepare(&second, &mut |_| Ok(b"test".to_vec()), &|| Ok(()))
        .unwrap();
    assert_eq!(
        i.activate(&second, "none", &|| Ok(())),
        Err("update_current_mismatch")
    );
    assert_eq!(
        i.activate(&second, first.hash(), &|| Err("cancelled")),
        Err("cancelled")
    );
    assert_eq!(
        i.current(&key, &|| Ok(())).unwrap().unwrap().hash(),
        first.hash()
    );
    i.activate(&second, first.hash(), &|| Ok(())).unwrap();
    i.finish(Ok(()), true).unwrap();
    with_installed_server(&f.0, &key, &|| Ok(()), |path| {
        assert_eq!(path, f.0.join(second.hash()).join("ekdys-server"));
        assert_eq!(
            Installation::open(&f.0, true).err(),
            Some("update_installation_busy")
        );
        Ok(())
    })
    .unwrap();
    assert_eq!(
        Running::at(&f.0.join(first.hash()).join("ekdys-cli")).err(),
        Some("update_running_version_stale")
    );
    let running = Running::at(&f.0.join(second.hash()).join("ekdys-cli")).unwrap();
    running.finish(Ok(())).unwrap();
    assert!(f.0.join(first.hash()).join("ekdys-worker").exists());
}
#[test]
fn incomplete_tampered_linked_and_missing_current_fail_closed_then_explicit_candidate_recovers() {
    let f = Fixture::new();
    let (first, key) = release(1);
    let i = Installation::open(&f.0, true).unwrap();
    assert_eq!(
        i.prepare(&first, &mut |_| Ok(b"bad".to_vec()), &|| Ok(())),
        Err("update_artifact_mismatch")
    );
    assert!(i.load(first.hash(), &key, true, &|| Ok(())).is_err());
    assert!(i.current(&key, &|| Ok(())).unwrap().is_none());
    let (second, _) = release(2);
    i.prepare(&second, &mut |_| Ok(b"test".to_vec()), &|| Ok(()))
        .unwrap();
    let verified = i.load(second.hash(), &key, true, &|| Ok(())).unwrap();
    i.activate(&verified, "none", &|| Ok(())).unwrap();
    fs::remove_file(f.0.join(second.hash()).join("ekdys-worker")).unwrap();
    symlink("ekdys-cli", f.0.join(second.hash()).join("ekdys-worker")).unwrap();
    assert!(i.current(&key, &|| Ok(())).is_err());
    fs::remove_file(f.0.join("current")).unwrap();
    assert!(i.recovery_required().unwrap());
    i.finish(Ok(()), true).unwrap();
    assert_eq!(
        with_installed_server(&f.0, &key, &|| Ok(()), |_| panic!(
            "recovery must block launch"
        )),
        Err::<(), _>("update_recovery_required")
    );
}

#[test]
fn interrupted_selection_blocks_old_startup_and_recovers_same_candidate_or_newer_floor() {
    let f = Fixture::new();
    let (first, key) = release(1);
    let i = Installation::open(&f.0, true).unwrap();
    i.prepare(&first, &mut |_| Ok(b"test".to_vec()), &|| Ok(()))
        .unwrap();
    let calls = std::cell::Cell::new(0);
    let fail_after_floor = || {
        let n = calls.get() + 1;
        calls.set(n);
        if n == 3 { Err("cancelled") } else { Ok(()) }
    };
    assert_eq!(
        i.activate(&first, "none", &fail_after_floor),
        Err("update_commit_unknown")
    );
    assert!(i.recovery_required().unwrap());
    assert_eq!(
        i.current(&key, &|| Ok(())).unwrap().unwrap().hash(),
        first.hash()
    );
    i.finish(Ok(()), false).unwrap();
    assert_eq!(
        Running::at(&f.0.join(first.hash()).join("ekdys-cli")).err(),
        Some("update_running_version_stale")
    );
    let i = Installation::open(&f.0, true).unwrap();
    let verified = i.load(first.hash(), &key, true, &|| Ok(())).unwrap();
    i.activate(&verified, first.hash(), &|| Ok(())).unwrap();
    assert!(!i.recovery_required().unwrap());
    let (second, _) = release(2);
    i.prepare(&second, &mut |_| Ok(b"test".to_vec()), &|| Ok(()))
        .unwrap();
    i.activate(&second, first.hash(), &|| Ok(())).unwrap();
    fs::remove_file(f.0.join("current")).unwrap();
    assert!(i.recovery_required().unwrap());
    i.activate(&second, second.hash(), &|| Ok(())).unwrap();
    assert!(!i.recovery_required().unwrap());
    i.finish(Ok(()), true).unwrap();
}
