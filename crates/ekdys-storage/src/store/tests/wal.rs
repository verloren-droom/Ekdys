//! Retain bounded WAL allocations across ordinary encrypted writes, report a
//! real pinned-reader refusal, and shrink an oversized committed copy on write.

use super::*;
use std::os::unix::fs::PermissionsExt;

fn wal_path(fixture: &Fixture) -> PathBuf {
    fixture.directory.join("records.db-wal")
}

fn checkpoint_status(connection: &Connection) -> (i64, i64, i64) {
    connection
        .query_row("PRAGMA main.wal_checkpoint(NOOP)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap()
}

fn protected_full(connection: &Connection) {
    let synchronous: i64 = connection
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .unwrap();
    let memory: String = connection
        .pragma_query_value(None, "cipher_memory_security", |row| row.get(0))
        .unwrap();
    assert_eq!(synchronous, 2);
    assert_eq!(memory, "1");
}

fn reach_maintenance(store: &mut Store, host: &Host, mut revision: u64, value: &mut [u8]) -> u64 {
    for _ in 0..64 {
        if checkpoint_status(store.connection().unwrap()).1 >= WAL_CHECKPOINT_FRAMES {
            return revision;
        }
        // Model distinct edits instead of writing an unchanged BLOB, which
        // SQLite can legitimately avoid dirtying in full.
        let next = value[0].wrapping_add(1);
        value.fill(next);
        revision = write(store, host, Some(revision), value);
    }
    panic!("synthetic encrypted writes did not reach the WAL maintenance boundary");
}

#[test]
fn bounded_wal_reuse_survives_reader_busy_then_rejects_untrusted_sidecar_and_recovers() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let mut value = Zeroizing::new(vec![0xc6; MAX_RECORD_BYTES]);
    let mut revision = write(&mut store, &host, None, value.as_slice());
    protected_full(store.connection().unwrap());
    // Complete one generation before opening the pinned reader. The next
    // maintenance attempt must then report BUSY explicitly.
    revision = reach_maintenance(&mut store, &host, revision, value.as_mut_slice());

    // This second native connection is private to the fixture. The public
    // Store lease still prevents a competing product owner from being opened.
    let reader = match connection::open(
        &store.location,
        fixture.key().into_bytes(&fixture.context).unwrap(),
    ) {
        Ok(reader) => reader,
        Err(failure) => panic!("private WAL reader failed: {}", failure.code),
    };
    reader.execute_batch("BEGIN DEFERRED").unwrap();
    let observed: i64 = reader
        .query_row(
            "SELECT revision FROM ekdys_records WHERE record_id=?1",
            [RECORD],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(observed, revision as i64);
    let before_busy = store.usage;
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(revision),
                CANDIDATE,
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_checkpoint_busy")
    );
    assert!(store.state == State::Ready);
    assert!(store.usage == before_busy);
    assert!(store.connection().unwrap().is_autocommit());
    expect_record(&mut store, &host, revision, value.as_slice());
    reader.execute_batch("ROLLBACK").unwrap();
    assert!(connection::close(reader).is_ok());

    let mut restarts = 0;
    let mut previous_frames = checkpoint_status(store.connection().unwrap()).1;
    for _ in 0..64 {
        let next = value[0].wrapping_add(1);
        value.fill(next);
        revision = write(&mut store, &host, Some(revision), value.as_slice());
        let (busy, frames, checkpointed) = checkpoint_status(store.connection().unwrap());
        assert_eq!(busy, 0);
        assert!(frames >= 0 && checkpointed >= 0 && checkpointed <= frames);
        restarts += usize::from(frames < previous_frames);
        previous_frames = frames;
        assert!(store.location.wal_size().unwrap() <= WAL_REUSE_BYTES);
    }
    assert!(
        restarts >= 3,
        "ordinary encrypted WAL was not reused across generations"
    );
    protected_full(store.connection().unwrap());
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(revision - 1),
                CANDIDATE,
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_revision_conflict"),
    );
    expect_record(&mut store, &host, revision, value.as_slice());

    // At a real maintenance point, private-file failure is an explicit source
    // retirement, not a busy result or permission repair that revives the owner.
    revision = reach_maintenance(&mut store, &host, revision, value.as_mut_slice());
    fs::set_permissions(wal_path(&fixture), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(revision),
                CANDIDATE,
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_permissions"),
    );
    assert!(store.state == State::Retired);
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("storage_unavailable")
    );
    fs::set_permissions(wal_path(&fixture), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(store.lock(), Err("storage_unavailable"));
    store.close().unwrap();
    drop(store);

    let fresh_host = authorized_host();
    let mut recovered = fixture.open(&fresh_host);
    assert_eq!(
        recovered.begin_read(&host, RECORD).err(),
        Some("storage_wrong_host")
    );
    expect_record(&mut recovered, &fresh_host, revision, value.as_slice());
    assert_eq!(
        write(&mut recovered, &fresh_host, Some(revision), RECOVERED),
        revision + 1
    );
    protected_full(recovered.connection().unwrap());
    recovered.close().unwrap();
    drop(recovered);
}

#[test]
fn oversized_encrypted_copy_is_shrunk_only_after_fresh_write_authorization() {
    let mut fixture = Fixture::new();
    fixture.context = Context::new(
        *fixture.context.store_id(),
        PLUGIN,
        "subject:synthetic",
        Limits::new(48, 48 * MAX_RECORD_BYTES as u64).unwrap(),
    )
    .unwrap();
    fixture.sealed_key = SealedKey::generate(
        Zeroizing::new(*fixture.wrapping_root),
        &fixture.context,
        KEY_EPOCH,
    )
    .unwrap();
    let mut host = authorized_host();
    let mut source = fixture.create(&host);
    let mut value = Zeroizing::new(vec![0xc8; MAX_RECORD_BYTES]);
    for index in 0..48 {
        value[0] = index;
        assert_eq!(
            source
                .begin_write(
                    &host,
                    &format!("draft:{index}"),
                    None,
                    value.as_slice(),
                    crate::Compression::Disabled
                )
                .unwrap()
                .commit(&host)
                .unwrap(),
            u64::from(index) + 1,
        );
    }
    let target_directory = fixture.directory.join("copy");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&target_directory)
        .unwrap();
    let target_path = target_directory.join("records.db");
    let target_key = SealedKey::generate(
        Zeroizing::new(*fixture.wrapping_root),
        &fixture.context,
        KEY_EPOCH + 1,
    )
    .unwrap();
    let unseal = || {
        SealedKey::open(
            target_key.as_bytes(),
            &target_key.hash(),
            Zeroizing::new(*fixture.wrapping_root),
            &fixture.context,
            KEY_EPOCH + 1,
        )
        .unwrap()
    };
    let mut target = source
        .begin_copy(&host, &target_path, unseal(), &|| false)
        .unwrap()
        .commit(&host)
        .unwrap();
    assert!(target.location.wal_size().unwrap() > WAL_REUSE_BYTES);
    assert!(checkpoint_status(target.connection().unwrap()).1 >= WAL_CHECKPOINT_FRAMES);
    protected_full(target.connection().unwrap());
    let before_denial = target.usage;
    let before_bytes = target.location.wal_size().unwrap();
    host.decide(
        PLUGIN,
        Capability::StorageWrite,
        Consent::Deny,
        Duration::from_secs(60),
    )
    .unwrap();
    assert_eq!(
        target
            .begin_write(
                &host,
                "draft:0",
                Some(1),
                CANDIDATE,
                crate::Compression::Disabled
            )
            .err(),
        Some("plugin_disabled")
    );
    assert!(target.usage == before_denial);
    assert_eq!(target.location.wal_size().unwrap(), before_bytes);
    host.decide(
        PLUGIN,
        Capability::StorageWrite,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    host.enable(PLUGIN).unwrap();
    assert_eq!(
        target
            .begin_write(
                &host,
                "draft:0",
                Some(1),
                RECOVERED,
                crate::Compression::Disabled
            )
            .unwrap()
            .commit(&host)
            .unwrap(),
        2,
    );
    assert!(target.location.wal_size().unwrap() < before_bytes);
    assert!(target.location.wal_size().unwrap() <= WAL_REUSE_BYTES);
    assert_eq!(
        target
            .begin_write(
                &host,
                "draft:0",
                Some(1),
                CANDIDATE,
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_revision_conflict")
    );
    let record = target
        .begin_read(&host, "draft:0")
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 2);
    assert!(record.value.as_slice() == RECOVERED);
    protected_full(target.connection().unwrap());
    target.close().unwrap();
    drop(target);
    source.close().unwrap();
    drop(source);

    let fresh_host = authorized_host();
    let mut reopened =
        Store::open(&target_path, unseal(), fixture.context.clone(), &fresh_host).unwrap();
    assert_eq!(
        reopened.begin_read(&host, "draft:0").err(),
        Some("storage_wrong_host")
    );
    for index in [0, 24, 47] {
        let record = reopened
            .begin_read(&fresh_host, &format!("draft:{index}"))
            .unwrap()
            .finish(&fresh_host)
            .unwrap()
            .unwrap();
        if index == 0 {
            assert_eq!(record.revision, 2);
            assert!(record.value.as_slice() == RECOVERED);
        } else {
            assert_eq!(record.revision, u64::from(index) + 1);
            value[0] = index;
            assert!(record.value.as_slice() == value.as_slice());
        }
    }
    protected_full(reopened.connection().unwrap());
    reopened.close().unwrap();
    drop(reopened);
}
