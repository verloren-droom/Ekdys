//! A live native connection cannot silently keep using a location whose
//! private-file admission has changed. Repair requires a fresh Store owner.

use super::*;
use std::{
    fs::{OpenOptions, Permissions},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
};

#[derive(Clone, Copy)]
enum Change {
    DatabaseMode,
    DirectoryMode,
    WalMode,
    DatabaseReplacement,
    DirectoryReplacement,
    DatabaseLink,
    DirectorySymlink,
    WalSymlink,
    JournalFifo,
}

const CHANGES: [Change; 9] = [
    Change::DatabaseMode,
    Change::DirectoryMode,
    Change::WalMode,
    Change::DatabaseReplacement,
    Change::DirectoryReplacement,
    Change::DatabaseLink,
    Change::DirectorySymlink,
    Change::WalSymlink,
    Change::JournalFifo,
];

struct ChangedLocation {
    directory: PathBuf,
    change: Change,
    repaired: bool,
}

impl ChangedLocation {
    fn apply(fixture: &Fixture, change: Change) -> Self {
        let directory = fixture.directory.clone();
        let database = directory.join("records.db");
        match change {
            Change::DatabaseMode => {
                fs::set_permissions(database, Permissions::from_mode(0o644)).unwrap();
            }
            Change::DirectoryMode => {
                fs::set_permissions(&directory, Permissions::from_mode(0o755)).unwrap();
            }
            Change::WalMode => {
                fs::set_permissions(
                    directory.join("records.db-wal"),
                    Permissions::from_mode(0o644),
                )
                .unwrap();
            }
            Change::DatabaseReplacement => {
                fs::rename(&database, directory.join("saved.db")).unwrap();
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(database)
                    .unwrap();
            }
            Change::DirectoryReplacement => {
                fs::rename(&directory, directory.with_extension("saved")).unwrap();
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&directory)
                    .unwrap();
            }
            Change::DatabaseLink => {
                fs::hard_link(database, directory.join("linked.db")).unwrap();
            }
            Change::DirectorySymlink => {
                let saved = directory.with_extension("saved");
                fs::rename(&directory, &saved).unwrap();
                symlink(saved, &directory).unwrap();
            }
            Change::WalSymlink => {
                let saved = directory.join("saved.wal");
                let wal = directory.join("records.db-wal");
                fs::rename(&wal, &saved).unwrap();
                symlink(saved, wal).unwrap();
            }
            Change::JournalFifo => {
                nix::unistd::mkfifo(
                    &directory.join("records.db-journal"),
                    nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
                )
                .unwrap();
            }
        }
        Self {
            directory,
            change,
            repaired: false,
        }
    }

    fn error(&self) -> &'static str {
        match self.change {
            Change::DatabaseMode | Change::DirectoryMode | Change::WalMode => "storage_permissions",
            Change::DatabaseReplacement
            | Change::DirectoryReplacement
            | Change::DatabaseLink
            | Change::DirectorySymlink
            | Change::WalSymlink
            | Change::JournalFifo => "storage_invalid_target",
        }
    }

    fn repair(&mut self) {
        if self.repaired {
            return;
        }
        let database = self.directory.join("records.db");
        match self.change {
            Change::DatabaseMode => {
                fs::set_permissions(database, Permissions::from_mode(0o600)).unwrap();
            }
            Change::DirectoryMode => {
                fs::set_permissions(&self.directory, Permissions::from_mode(0o700)).unwrap();
            }
            Change::WalMode => {
                fs::set_permissions(
                    self.directory.join("records.db-wal"),
                    Permissions::from_mode(0o600),
                )
                .unwrap();
            }
            Change::DatabaseReplacement => {
                fs::remove_file(&database).unwrap();
                fs::rename(self.directory.join("saved.db"), database).unwrap();
            }
            Change::DirectoryReplacement => {
                fs::remove_dir(&self.directory).unwrap();
                fs::rename(self.directory.with_extension("saved"), &self.directory).unwrap();
            }
            Change::DatabaseLink => {
                fs::remove_file(self.directory.join("linked.db")).unwrap();
            }
            Change::DirectorySymlink => {
                fs::remove_file(&self.directory).unwrap();
                fs::rename(self.directory.with_extension("saved"), &self.directory).unwrap();
            }
            Change::WalSymlink => {
                fs::remove_file(self.directory.join("records.db-wal")).unwrap();
                fs::rename(
                    self.directory.join("saved.wal"),
                    self.directory.join("records.db-wal"),
                )
                .unwrap();
            }
            Change::JournalFifo => {
                fs::remove_file(self.directory.join("records.db-journal")).unwrap();
            }
        }
        self.repaired = true;
    }
}

impl Drop for ChangedLocation {
    fn drop(&mut self) {
        self.repair();
    }
}

fn initialized() -> (Fixture, Host, Store) {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    assert_eq!(write(&mut store, &host, None, ORIGINAL), 1);
    (fixture, host, store)
}

#[test]
fn invalid_sidecars_survive_rejected_open_and_create_before_fresh_authorized_recovery() {
    #[derive(Clone, Copy, Debug)]
    enum SidecarChange {
        DanglingSymlink,
        Symlink,
        Fifo,
        Directory,
        HardLink,
        Permissions,
    }

    for suffix in ["-wal", "-shm", "-journal"] {
        for change in [
            SidecarChange::DanglingSymlink,
            SidecarChange::Symlink,
            SidecarChange::Fifo,
            SidecarChange::Directory,
            SidecarChange::HardLink,
            SidecarChange::Permissions,
        ] {
            let (fixture, host, mut store) = initialized();
            store.close().unwrap();
            drop(store);
            let database = fixture.directory.join("records.db");
            let ciphertext = fs::read(&database).unwrap();
            assert!(
                !ciphertext
                    .windows(ORIGINAL.len())
                    .any(|part| part == ORIGINAL)
            );
            for absent in ["-wal", "-shm", "-journal"] {
                assert!(matches!(
                    fixture.directory.join(format!("records.db{absent}")).symlink_metadata(),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound
                ));
            }
            let sidecar = fixture.directory.join(format!("records.db{suffix}"));
            let target = fixture.directory.join("sidecar-target");
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&target)
                .unwrap();
            fs::write(&target, b"synthetic unrelated sidecar target").unwrap();
            let target_bytes = fs::read(&target).unwrap();
            match change {
                SidecarChange::DanglingSymlink => {
                    symlink(fixture.directory.join("missing-sidecar-target"), &sidecar).unwrap();
                }
                SidecarChange::Symlink => symlink(&target, &sidecar).unwrap(),
                SidecarChange::Fifo => {
                    nix::unistd::mkfifo(
                        &sidecar,
                        nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
                    )
                    .unwrap();
                }
                SidecarChange::Directory => {
                    fs::DirBuilder::new().mode(0o700).create(&sidecar).unwrap();
                }
                SidecarChange::HardLink => fs::hard_link(&target, &sidecar).unwrap(),
                SidecarChange::Permissions => {
                    fs::copy(&target, &sidecar).unwrap();
                    fs::set_permissions(&sidecar, Permissions::from_mode(0o644)).unwrap();
                }
            }
            let before = sidecar.symlink_metadata().unwrap();
            let expected = if matches!(change, SidecarChange::Permissions) {
                "storage_permissions"
            } else {
                "storage_invalid_target"
            };
            for create in [false, true] {
                let result = if create {
                    Store::create(&database, fixture.key(), fixture.context.clone(), &host)
                } else {
                    Store::open(&database, fixture.key(), fixture.context.clone(), &host)
                };
                assert_eq!(result.err(), Some(expected), "{suffix} {change:?}");
                let after = sidecar.symlink_metadata().unwrap();
                assert_eq!(
                    (after.dev(), after.ino(), after.mode(), after.nlink()),
                    (before.dev(), before.ino(), before.mode(), before.nlink())
                );
                assert_eq!(fs::read(&database).unwrap(), ciphertext);
                assert_eq!(fs::read(&target).unwrap(), target_bytes);
                if matches!(change, SidecarChange::Permissions) {
                    assert_eq!(fs::read(&sidecar).unwrap(), target_bytes);
                }
            }
            // Only the fixture repairs its own fault; Store never removes an
            // unknown sidecar or resumes a rejected candidate automatically.
            if matches!(change, SidecarChange::Directory) {
                fs::remove_dir(&sidecar).unwrap();
            } else {
                fs::remove_file(&sidecar).unwrap();
            }
            let mut fresh_host = installed_host();
            let mut recovered = fixture.open(&fresh_host);
            assert_eq!(
                recovered.begin_read(&fresh_host, RECORD).err(),
                Some("plugin_disabled")
            );
            for capability in [Capability::StorageRead, Capability::StorageWrite] {
                fresh_host
                    .decide(PLUGIN, capability, Consent::Allow, Duration::from_secs(60))
                    .unwrap();
            }
            fresh_host.enable(PLUGIN).unwrap();
            expect_record(&mut recovered, &fresh_host, 1, ORIGINAL);
            assert_eq!(write(&mut recovered, &fresh_host, Some(1), RECOVERED), 2);
            recovered.close().unwrap();
            drop(recovered);
            let mut confirmed = fixture.open(&fresh_host);
            expect_record(&mut confirmed, &fresh_host, 2, RECOVERED);
            confirmed.close().unwrap();
        }
    }
}

fn retired_then_recovered(fixture: &Fixture, host: &Host, mut store: Store, usage: Usage) {
    assert!(store.state == State::Retired);
    assert!(store.usage == usage);
    assert!(store.connection.as_ref().unwrap().is_autocommit());
    assert_eq!(
        store.begin_read(host, RECORD).err(),
        Some("storage_unavailable")
    );
    assert_eq!(store.lock(), Err("storage_unavailable"));
    assert_eq!(
        store.unlock(fixture.key(), host),
        Err("storage_unavailable")
    );
    assert_eq!(
        Store::open(
            &fixture.directory.join("records.db"),
            fixture.key(),
            fixture.context.clone(),
            host,
        )
        .err(),
        Some("storage_busy")
    );
    store.close().unwrap();
    drop(store);

    let mut fresh_host = authorized_host();
    fresh_host
        .decide(
            PLUGIN,
            Capability::StorageRead,
            Consent::Deny,
            Duration::ZERO,
        )
        .unwrap();
    fresh_host
        .decide(
            PLUGIN,
            Capability::StorageWrite,
            Consent::Deny,
            Duration::ZERO,
        )
        .unwrap();
    let mut recovered = fixture.open(&fresh_host);
    assert_eq!(
        recovered.begin_read(&fresh_host, RECORD).err(),
        Some("plugin_disabled")
    );
    assert_eq!(
        recovered
            .begin_write(
                &fresh_host,
                RECORD,
                Some(1),
                RECOVERED,
                crate::Compression::Disabled
            )
            .err(),
        Some("plugin_disabled")
    );
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        fresh_host
            .decide(PLUGIN, capability, Consent::Allow, Duration::from_secs(60))
            .unwrap();
    }
    fresh_host.enable(PLUGIN).unwrap();
    expect_record(&mut recovered, &fresh_host, 1, ORIGINAL);
    assert!(recovered.usage == usage);
    assert_eq!(write(&mut recovered, &fresh_host, Some(1), RECOVERED), 2);
    recovered.close().unwrap();
    drop(recovered);
    let mut confirmed = fixture.open(&fresh_host);
    expect_record(&mut confirmed, &fresh_host, 2, RECOVERED);
    confirmed.close().unwrap();
}

#[test]
fn ordinary_read_and_write_admission_reject_changed_locations_before_native_work_and_new_owner_recovers()
 {
    for change in CHANGES {
        for read in [true, false] {
            let (fixture, host, mut store) = initialized();
            let usage = store.usage;
            let mut changed = ChangedLocation::apply(&fixture, change);
            let error = if read {
                store.begin_read(&host, RECORD).err()
            } else {
                store
                    .begin_write(
                        &host,
                        RECORD,
                        Some(1),
                        CANDIDATE,
                        crate::Compression::Disabled,
                    )
                    .err()
            };
            assert_eq!(error, Some(changed.error()));
            changed.repair();
            retired_then_recovered(&fixture, &host, store, usage);
        }
    }
}

#[test]
fn in_flight_reads_never_deliver_after_location_changes_and_repair_does_not_revive_the_owner() {
    for change in CHANGES {
        for missing in [false, true] {
            let (fixture, host, mut store) = initialized();
            let usage = store.usage;
            let pending = store
                .begin_read(&host, if missing { "draft:missing" } else { RECORD })
                .unwrap();
            let mut changed = ChangedLocation::apply(&fixture, change);
            assert_eq!(pending.finish(&host).err(), Some(changed.error()));
            changed.repair();
            retired_then_recovered(&fixture, &host, store, usage);
        }
    }
}

#[test]
fn in_flight_writes_reject_changed_locations_and_roll_back_before_fresh_authorized_recovery() {
    for change in CHANGES {
        let (fixture, host, mut store) = initialized();
        let usage = store.usage;
        let pending = store
            .begin_write(
                &host,
                RECORD,
                Some(1),
                CANDIDATE,
                crate::Compression::Disabled,
            )
            .unwrap();
        let mut changed = ChangedLocation::apply(&fixture, change);
        assert_eq!(pending.commit(&host), Err(changed.error()));
        changed.repair();
        retired_then_recovered(&fixture, &host, store, usage);
    }
}

#[test]
fn authorization_rejection_precedes_location_diagnostics_and_location_rollback_failure_is_reported_once()
 {
    for write in [false, true] {
        let (fixture, mut host, mut store) = initialized();
        let mut changed = ChangedLocation::apply(&fixture, Change::DatabaseMode);
        let foreign_host = authorized_host();
        let foreign_error = if write {
            store
                .begin_write(
                    &foreign_host,
                    RECORD,
                    Some(1),
                    CANDIDATE,
                    crate::Compression::Disabled,
                )
                .err()
        } else {
            store.begin_read(&foreign_host, RECORD).err()
        };
        assert_eq!(foreign_error, Some("storage_wrong_host"));
        assert!(store.state == State::Ready);
        host.decide(
            PLUGIN,
            Capability::StorageRead,
            Consent::Deny,
            Duration::ZERO,
        )
        .unwrap();
        host.decide(
            PLUGIN,
            Capability::StorageWrite,
            Consent::Deny,
            Duration::ZERO,
        )
        .unwrap();
        let error = if write {
            store
                .begin_write(
                    &host,
                    RECORD,
                    Some(1),
                    CANDIDATE,
                    crate::Compression::Disabled,
                )
                .err()
        } else {
            store.begin_read(&host, RECORD).err()
        };
        assert_eq!(error, Some("plugin_disabled"));
        assert!(store.state == State::Ready);
        changed.repair();
        store.close().unwrap();
    }
    let (fixture, host, mut store) = initialized();
    let foreign_host = authorized_host();
    let pending = store.begin_read(&host, RECORD).unwrap();
    let mut changed = ChangedLocation::apply(&fixture, Change::DatabaseMode);
    assert_eq!(
        pending.finish(&foreign_host).err(),
        Some("storage_wrong_host")
    );
    changed.repair();
    assert!(store.state == State::Ready);
    expect_record(&mut store, &host, 1, ORIGINAL);
    let pending = store
        .begin_write(
            &host,
            RECORD,
            Some(1),
            CANDIDATE,
            crate::Compression::Disabled,
        )
        .unwrap();
    let mut changed = ChangedLocation::apply(&fixture, Change::DatabaseMode);
    assert_eq!(pending.commit(&foreign_host), Err("storage_wrong_host"));
    changed.repair();
    assert!(store.state == State::Ready);
    expect_record(&mut store, &host, 1, ORIGINAL);
    store.close().unwrap();
    drop(store);

    let (fixture, mut host, mut store) = initialized();
    let pending = store.begin_read(&host, RECORD).unwrap();
    let mut changed = ChangedLocation::apply(&fixture, Change::DatabaseMode);
    host.decide(
        PLUGIN,
        Capability::StorageRead,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    assert_eq!(pending.finish(&host).err(), Some("stale_ticket"));
    changed.repair();
    assert!(store.state == State::Ready);
    host.decide(
        PLUGIN,
        Capability::StorageRead,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    host.enable(PLUGIN).unwrap();
    expect_record(&mut store, &host, 1, ORIGINAL);
    store.close().unwrap();
    drop(store);

    let (fixture, mut host, mut store) = initialized();
    let pending = store
        .begin_write(
            &host,
            RECORD,
            Some(1),
            CANDIDATE,
            crate::Compression::Disabled,
        )
        .unwrap();
    let mut changed = ChangedLocation::apply(&fixture, Change::DatabaseMode);
    host.decide(
        PLUGIN,
        Capability::StorageWrite,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    assert_eq!(pending.commit(&host), Err("stale_ticket"));
    changed.repair();
    assert!(store.state == State::Ready);
    assert!(store.connection.as_ref().unwrap().is_autocommit());
    host.decide(
        PLUGIN,
        Capability::StorageWrite,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    host.enable(PLUGIN).unwrap();
    expect_record(&mut store, &host, 1, ORIGINAL);
    store.close().unwrap();
    drop(store);

    let (fixture, host, mut store) = initialized();
    let usage = store.usage;
    let rejected = RejectedTransactions::install(store.connection.as_mut().unwrap(), true);
    let pending = store
        .begin_write(
            &host,
            RECORD,
            Some(1),
            CANDIDATE,
            crate::Compression::Disabled,
        )
        .unwrap();
    let mut changed = ChangedLocation::apply(&fixture, Change::DatabaseMode);
    assert_eq!(pending.commit(&host), Err("storage_rollback_failed"));
    rejected.assert_attempts(0, 1);
    assert!(store.state == State::Retired);
    assert!(!store.connection.as_ref().unwrap().is_autocommit());
    assert!(store.usage == usage);
    changed.repair();
    assert_eq!(store.lock(), Err("storage_unavailable"));
    rejected.assert_attempts(0, 1);
    RejectedTransactions::remove(store.connection.as_mut().unwrap());
    store.close().unwrap();
    drop(store);
    rejected.assert_attempts(0, 1);
    let fresh_host = authorized_host();
    let mut recovered = fixture.open(&fresh_host);
    expect_record(&mut recovered, &fresh_host, 1, ORIGINAL);
    assert_eq!(write(&mut recovered, &fresh_host, Some(1), RECOVERED), 2);
    recovered.close().unwrap();
    drop(recovered);
}
