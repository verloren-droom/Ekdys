//! A final parent symlink cannot turn an otherwise valid private directory
//! into an admitted Store location. Ancestor symlinks remain a separate trust.

use super::*;
use std::{os::unix::fs::symlink, path::Path};

fn target_paths(fixture: &Fixture, spelling: &str) -> (PathBuf, PathBuf) {
    let directory = fixture.directory.join("target");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let alias = fixture.directory.join("target-link");
    symlink(&directory, &alias).unwrap();
    let mut supplied = alias.into_os_string();
    supplied.push(spelling);
    supplied.push("/records.db");
    (directory.join("records.db"), supplied.into())
}

fn replacement_key(fixture: &Fixture, sealed: &SealedKey) -> DataKey {
    SealedKey::open(
        sealed.as_bytes(),
        &sealed.hash(),
        Zeroizing::new(*fixture.wrapping_root),
        &fixture.context,
        KEY_EPOCH + 1,
    )
    .unwrap()
}

fn assert_empty_parent(path: &Path) {
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 0);
}

#[test]
fn trusted_ancestor_symlink_keeps_a_real_final_parent_usable_after_restart() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let ancestor = fixture.directory.join("ancestor");
    fs::DirBuilder::new().mode(0o700).create(&ancestor).unwrap();
    let directory = ancestor.join("target");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let alias = fixture.directory.join("ancestor-link");
    symlink(&ancestor, &alias).unwrap();
    let supplied = alias.join("target/records.db");
    let path = directory.join("records.db");
    let mut original =
        Store::create(&supplied, fixture.key(), fixture.context.clone(), &host).unwrap();
    assert_eq!(write(&mut original, &host, None, ORIGINAL), 1);
    original.close().unwrap();
    drop(original);

    let fresh_host = authorized_host();
    let mut recovered =
        Store::open(&path, fixture.key(), fixture.context.clone(), &fresh_host).unwrap();
    assert_eq!(
        recovered.begin_read(&host, RECORD).err(),
        Some("storage_wrong_host")
    );
    expect_record(&mut recovered, &fresh_host, 1, ORIGINAL);
    assert_eq!(write(&mut recovered, &fresh_host, Some(1), RECOVERED), 2);
    recovered.close().unwrap();
    drop(recovered);
    let mut confirmed = Store::open(
        &supplied,
        fixture.key(),
        fixture.context.clone(),
        &fresh_host,
    )
    .unwrap();
    expect_record(&mut confirmed, &fresh_host, 2, RECOVERED);
    confirmed.close().unwrap();
}

#[test]
fn create_and_open_reject_final_parent_symlinks_before_correct_path_fresh_host_recovery() {
    // Preserve the caller's spelling around the final parent. Path handling
    // must not resolve the symlink before checking its admission rules.
    for spelling in ["", "/", "/."] {
        let fixture = Fixture::new();
        let host = authorized_host();
        let (path, supplied) = target_paths(&fixture, spelling);
        assert_eq!(
            Store::create(&supplied, fixture.key(), fixture.context.clone(), &host).err(),
            Some("storage_invalid_target")
        );
        assert_empty_parent(&path);

        let mut original =
            Store::create(&path, fixture.key(), fixture.context.clone(), &host).unwrap();
        assert_eq!(write(&mut original, &host, None, ORIGINAL), 1);
        original.close().unwrap();
        drop(original);
        let before = fs::read(&path).unwrap();
        assert_eq!(
            Store::open(&supplied, fixture.key(), fixture.context.clone(), &host).err(),
            Some("storage_invalid_target")
        );
        assert_eq!(fs::read(&path).unwrap(), before);

        let fresh_host = authorized_host();
        let mut recovered =
            Store::open(&path, fixture.key(), fixture.context.clone(), &fresh_host).unwrap();
        assert_eq!(
            recovered.begin_read(&host, RECORD).err(),
            Some("storage_wrong_host")
        );
        expect_record(&mut recovered, &fresh_host, 1, ORIGINAL);
        assert_eq!(write(&mut recovered, &fresh_host, Some(1), RECOVERED), 2);
        recovered.close().unwrap();
        drop(recovered);
        let mut confirmed =
            Store::open(&path, fixture.key(), fixture.context.clone(), &fresh_host).unwrap();
        expect_record(&mut confirmed, &fresh_host, 2, RECOVERED);
        confirmed.close().unwrap();
    }
}

#[test]
fn copy_and_handoff_reject_distinct_parent_symlinks_without_retiring_the_source() {
    for spelling in ["", "/", "/."] {
        let fixture = Fixture::new();
        let host = authorized_host();
        let mut source = fixture.create(&host);
        assert_eq!(write(&mut source, &host, None, ORIGINAL), 1);
        let (path, supplied) = target_paths(&fixture, spelling);
        let sealed = SealedKey::generate(
            Zeroizing::new(*fixture.wrapping_root),
            &fixture.context,
            KEY_EPOCH + 1,
        )
        .unwrap();
        assert_eq!(
            source
                .begin_copy(
                    &host,
                    &supplied,
                    replacement_key(&fixture, &sealed),
                    &|| false
                )
                .err(),
            Some("storage_invalid_target")
        );
        assert_empty_parent(&path);
        expect_record(&mut source, &host, 1, ORIGINAL);
        assert_eq!(write(&mut source, &host, Some(1), CANDIDATE), 2);

        let mut destination = source
            .begin_copy(&host, &path, replacement_key(&fixture, &sealed), &|| false)
            .unwrap()
            .commit(&host)
            .unwrap();
        expect_record(&mut destination, &host, 2, CANDIDATE);
        destination.close().unwrap();
        drop(destination);
        let before = fs::read(&path).unwrap();
        assert_eq!(
            source
                .begin_handoff(
                    &host,
                    &supplied,
                    replacement_key(&fixture, &sealed),
                    &|| false
                )
                .err(),
            Some("storage_invalid_target")
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        expect_record(&mut source, &host, 2, CANDIDATE);

        source
            .begin_handoff(&host, &path, replacement_key(&fixture, &sealed), &|| false)
            .unwrap()
            .commit(&host)
            .unwrap();
        assert_eq!(
            source.begin_read(&host, RECORD).err(),
            Some("storage_unavailable")
        );
        drop(source);
        let fresh_host = authorized_host();
        let mut recovered = Store::open(
            &path,
            replacement_key(&fixture, &sealed),
            fixture.context.clone(),
            &fresh_host,
        )
        .unwrap();
        assert_eq!(
            recovered.begin_read(&host, RECORD).err(),
            Some("storage_wrong_host")
        );
        expect_record(&mut recovered, &fresh_host, 2, CANDIDATE);
        assert_eq!(write(&mut recovered, &fresh_host, Some(2), RECOVERED), 3);
        recovered.close().unwrap();
        drop(recovered);
        let mut confirmed = Store::open(
            &path,
            replacement_key(&fixture, &sealed),
            fixture.context.clone(),
            &fresh_host,
        )
        .unwrap();
        expect_record(&mut confirmed, &fresh_host, 3, RECOVERED);
        confirmed.close().unwrap();
    }
}
